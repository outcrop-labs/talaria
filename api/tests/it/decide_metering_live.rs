// Live-DB + live-Redis proof that DECISION CALLS ARE METERED, NOT CAPPED:
// every request the decision port makes lands in the token ledger once —
// an admin's Test and a site's call alike, a request that answered three
// questions as one row and a chat host asked three questions as three — priced
// by the ledger's own precedence ($0 on a host you run, the reply's own
// charge on a cloud endpoint), shown on GET /api/cost as the Decisions group
// with the names the Decision models tab uses, and in no budget: neither
// `spend_since`, the budget's whole read, nor the enforcement that reads it.
// A decision host whose replies carry no charge is listed unpriced with a
// reason that offers no fix, and the unpriced alert leaves it out.
//
// THE STAND-IN AND THE HELPERS ARE decide_hosts_live's: one loopback
// listener per test, answering every POST with what the test set. These tests
// write the instance's one decision config row too, so they hold that
// module's lock (CI runs the two files apart anyway).
// House rule: #[ignore]d; ci.yml's api job runs it in its live-DB steps.
//
//   source ui/.env && cargo test -p talaria-api --test it decide_metering_live:: -- --ignored

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use talaria_api::gateway::budget::{BudgetLimits, BudgetPolicy, check_budget_under};
use talaria_api::gateway::usage::{
    DECISION_PREFIX, DecisionUsage, TokenCounts, cost_overview, priced_view, record_decision_usage,
    spend_since,
};
use talaria_decide::{Ask, Question};

use crate::decide_hosts_live::{
    PROBE_ANSWERS, SERIAL, add_host, admin, cleanup, endpoint, label, minted_admin, pick, restore,
    snapshot, stand_in,
};
use crate::support::live_app_state;

/// One booked request, as the priced view reads it.
#[derive(Debug, Clone, PartialEq)]
struct Booked {
    caller: String,
    class: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    prompt: i32,
    completion: i32,
    cost: Option<f64>,
    basis: Option<String>,
    latency_ms: Option<i32>,
}

async fn read(pg: &PgPool, endpoint: &str) -> Vec<Booked> {
    let sql = format!(
        "with priced as ({}) \
         select agent_model, endpoint_class, cost_provider, llm_model, prompt_tokens, \
                completion_tokens, cost::float8, cost_basis, latency_ms \
           from priced where source = 'decision' and endpoint = $1 \
          order by created_at, agent_model",
        priced_view()
    );
    type Row = (
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        i32,
        i32,
        Option<f64>,
        Option<String>,
        Option<i32>,
    );
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(endpoint)
        .fetch_all(pg)
        .await
        .expect("the ledger read");
    rows.into_iter()
        .map(
            |(caller, class, provider, model, prompt, completion, cost, basis, latency_ms)| {
                Booked {
                    caller,
                    class,
                    provider,
                    model,
                    prompt,
                    completion,
                    cost,
                    basis,
                    latency_ms,
                }
            },
        )
        .collect()
}

/// The rows under `endpoint` once `want` have landed — the ledger's writes
/// are detached, so they arrive just after the call that made them — and a
/// moment more, so one too many would show.
async fn booked(pg: &PgPool, endpoint: &str, want: usize) -> Vec<Booked> {
    for _ in 0..80 {
        if read(pg, endpoint).await.len() >= want {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    read(pg, endpoint).await
}

/// A chat completion that answers YES with logprobs, its usage and the
/// charge OpenRouter-shaped endpoints put on it.
const CHAT_WITH_CHARGE: &str = r#"{"id":"gen-meter-1","object":"chat.completion","created":1,"model":"judge-model","choices":[{"index":0,"message":{"role":"assistant","content":"YES"},"logprobs":{"content":[{"token":"YES","logprob":-0.05,"top_logprobs":[{"token":"YES","logprob":-0.05},{"token":"NO","logprob":-3.0}]}]},"finish_reason":"stop"}],"usage":{"prompt_tokens":60,"completion_tokens":1,"cost":0.00042}}"#;

/// The same answer from an OpenAI-style endpoint: the dated snapshot that
/// served the id asked for, and usage with no charge on it.
const CHAT_DATED_NO_CHARGE: &str = r#"{"id":"chatcmpl-meter-2","object":"chat.completion","created":1,"model":"judge-model-2026-01-01","choices":[{"index":0,"message":{"role":"assistant","content":"YES"},"logprobs":{"content":[{"token":"YES","logprob":-0.05,"top_logprobs":[{"token":"YES","logprob":-0.05},{"token":"NO","logprob":-3.0}]}]},"finish_reason":"stop"}],"usage":{"prompt_tokens":60,"completion_tokens":1}}"#;

/// How long the stand-in takes over each chat request of the Test — so each
/// answer's own time is told apart from the whole Test's, three times it.
const CHAT_DELAY_MS: u64 = 300;

/// A System One reply to the production-shaped ask: two answers, one request.
const TWO_ANSWERS: &str = r#"{"model":"stand-in-1","answers":{"a":{"type":"noul","noul":0.9},"b":{"type":"noul","noul":0.2}},"usage":{"input_tokens":30,"output_tokens":4}}"#;

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn a_test_and_a_site_call_book_their_requests_and_no_budget_counts_them() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    let cookie = minted_admin(&state).await;
    let si = stand_in().await;
    let http = talaria_retrieval_http::real_http();

    // ── A System One host you run (loopback: local, $0) ───────────────────
    let host_label = label();
    let id = add_host(
        &state,
        &cookie,
        json!({"preset": "custom", "label": host_label, "url": si.base, "wire": "systemone",
               "path": "/v1/decisions", "apiKey": "host-key-for-the-metering-test-0123456789"}),
    )
    .await;
    let books_as = format!("{DECISION_PREFIX}{id}");
    si.answer(200, PROBE_ANSWERS, 0);
    let (s1_status, s1_test) = admin(
        &state,
        &cookie,
        "POST",
        &format!("/api/admin/decide/hosts/{id}/test"),
        Some(json!({"model": "m"})),
    )
    .await;
    let s1_after_test = booked(&pg, &books_as, 1).await;
    // A site's call: two questions over one state, one request.
    pick(&state, &cookie, json!({"host": id, "model": "m"})).await;
    si.answer(200, TWO_ANSWERS, 0);
    let ask = Ask::new(json!({"ticket": "the deploy is failing"}))
        .site("ticket-relevance")
        .q("a", Question::noul("Is this urgent?"))
        .q("b", Question::noul("Is this a billing question?"));
    let s1_call = talaria_decide::try_decide(&state, &http, &ask).await;
    let s1_rows = booked(&pg, &books_as, 2).await;
    let s1_posts = si.posts("/v1/decisions").len();

    // ── A chat model on Your language models (a cloud endpoint, charged) ──
    let (ep, ep_name) = endpoint(
        &state,
        "custom",
        &format!("{}/v1", si.base),
        &["judge-model"],
        "ep-key-for-the-metering-test-0123456789",
        json!({}),
    )
    .await;
    si.answer(200, CHAT_WITH_CHARGE, CHAT_DELAY_MS);
    let (chat_status, chat_test) = admin(
        &state,
        &cookie,
        "POST",
        "/api/admin/decide/hosts/providers/test",
        Some(json!({"endpoint": ep, "model": "judge-model"})),
    )
    .await;
    let chat_after_test = booked(&pg, &ep_name, 3).await;
    pick(
        &state,
        &cookie,
        json!({"host": "providers", "endpoint": ep, "model": "judge-model"}),
    )
    .await;
    let one = Ask::new(json!({"ticket": "the deploy is failing"}))
        .site("workflow-match")
        .q("q", Question::noul("Does the deploy workflow apply?"));
    let chat_call = talaria_decide::try_decide(&state, &http, &one).await;
    let chat_rows = booked(&pg, &ep_name, 4).await;
    let chat_posts = si.posts("/v1/chat/completions").len();
    // An admin's "included in a plan" on the id the pick SENDS prices a call
    // whose reply names a dated snapshot of it, as it prices the endpoint's
    // chat calls: the row books the id sent.
    sqlx::query(
        "insert into model_price_overrides (endpoint, model, mode) values ($1, 'judge-model', 'included')",
    )
    .bind(&ep_name)
    .execute(&pg)
    .await
    .expect("the included price");
    si.answer(200, CHAT_DATED_NO_CHARGE, 0);
    let dated_call = talaria_decide::try_decide(&state, &http, &one).await;
    let dated_rows = booked(&pg, &ep_name, 5).await;

    // ── No budget counts any of it ───────────────────────────────────────
    let tested = spend_since(&pg, 24, Some("decide:test")).await.unwrap();
    let site = spend_since(&pg, 24, Some("decide:ticket-relevance"))
        .await
        .unwrap();
    let cap = BudgetPolicy {
        window_hours: 24,
        org: None,
        per_agent: None,
        agents: std::collections::HashMap::from([(
            "decide:test".to_string(),
            BudgetLimits {
                tokens: Some(1.0),
                usd: Some(0.000_001),
            },
        )]),
    };
    let denial = check_budget_under(&pg, &cap, "decide:test", BudgetLimits::default()).await;

    // ── The cost page ────────────────────────────────────────────────────
    let overview = cost_overview(&pg).await.expect("the overview");
    let (cost_status, cost_body) = admin(&state, &cookie, "GET", "/api/cost", None).await;

    restore(&pg, saved).await;
    cleanup(&pg).await;

    // A Test of a host that fans out: three answers, ONE request, one row.
    assert_eq!(s1_status, StatusCode::OK, "{s1_test}");
    assert_eq!(s1_test["ok"], json!(true), "{s1_test}");
    for p in ["noul", "choice", "score"] {
        assert_eq!(s1_test["outcomes"][p]["fanned"], json!(3), "{p}: {s1_test}");
    }
    assert_eq!(s1_after_test.len(), 1, "{s1_after_test:?}");
    let t = &s1_after_test[0];
    assert_eq!(t.caller, "decide:test");
    assert_eq!(t.class.as_deref(), Some("local"));
    assert_eq!(t.provider.as_deref(), Some("custom"));
    assert_eq!(t.model.as_deref(), Some("stand-in-1"));
    assert_eq!(
        (t.prompt, t.completion),
        (40, 6),
        "the request's usage, once"
    );
    assert_eq!(
        (t.cost, t.basis.as_deref()),
        (Some(0.0), Some("local")),
        "a host you run is $0"
    );
    assert!(t.latency_ms.is_some(), "its own time");
    // The site's call: two answers, one request, one row under the site.
    assert_eq!(s1_call.expect("it answers").len(), 2);
    assert_eq!(s1_posts, 2, "the Test's request and the call's");
    assert_eq!(s1_rows.len(), 2, "{s1_rows:?}");
    assert_eq!(s1_rows[1].caller, "decide:ticket-relevance");
    assert_eq!((s1_rows[1].prompt, s1_rows[1].completion), (30, 4));

    // A Test on the chat wire: three questions, three requests, three rows,
    // each its own request's usage, priced by the reply's own charge.
    assert_eq!(chat_status, StatusCode::OK, "{chat_test}");
    assert_eq!(
        chat_test["outcomes"]["noul"]["answered"],
        json!(true),
        "{chat_test}"
    );
    assert_eq!(
        chat_test["outcomes"]["noul"]["fanned"],
        json!(1),
        "{chat_test}"
    );
    // EACH ANSWER'S OWN REQUEST'S TIME: three requests of CHAT_DELAY_MS
    // each, so the whole Test's time (the old bug) is three times that and
    // fails the upper bound — on the Test's answer and on every row.
    let own = |ms: u64| (CHAT_DELAY_MS..3 * CHAT_DELAY_MS).contains(&ms);
    let noul_ms = chat_test["outcomes"]["noul"]["latencyMs"]
        .as_u64()
        .expect("the answer's time");
    assert!(
        own(noul_ms),
        "{noul_ms} ms is not one request's: {chat_test}"
    );
    assert_eq!(chat_after_test.len(), 3, "{chat_after_test:?}");
    for r in &chat_after_test {
        assert_eq!(r.caller, "decide:test");
        assert_eq!(r.class.as_deref(), Some("cloud"));
        assert_eq!(r.provider.as_deref(), Some("providers"));
        assert_eq!(r.model.as_deref(), Some("judge-model"));
        assert_eq!((r.prompt, r.completion), (60, 1));
        assert_eq!(r.basis.as_deref(), Some("provider"));
        assert!((r.cost.unwrap() - 0.00042).abs() < 1e-12, "{r:?}");
        let ms = r.latency_ms.expect("its own time");
        assert!(own(u64::try_from(ms).unwrap()), "{r:?}");
    }
    assert!(chat_call.expect("it answers")["q"].calibrated);
    assert_eq!(chat_posts, 4);
    assert_eq!(chat_rows.len(), 4, "{chat_rows:?}");
    assert_eq!(chat_rows[3].caller, "decide:workflow-match");
    // The dated reply: booked under the id sent, so the admin's "included"
    // prices it at $0, as it would the endpoint's own chat call.
    assert_eq!(
        dated_call.expect("it answers")["q"].model.as_deref(),
        Some("judge-model-2026-01-01")
    );
    assert_eq!(dated_rows.len(), 5, "{dated_rows:?}");
    let d = &dated_rows[4];
    assert_eq!(d.model.as_deref(), Some("judge-model"), "{d:?}");
    assert_eq!(
        (d.cost, d.basis.as_deref()),
        (Some(0.0), Some("included")),
        "{d:?}"
    );

    // No budget: the window under the Test's and the site's stamps is
    // empty, and a one-token, one-microdollar cap on the Test refuses nothing.
    assert_eq!((tested.tokens, tested.cost), (0, 0.0));
    assert_eq!((site.tokens, site.cost), (0, 0.0));
    assert!(denial.is_none(), "{denial:?}");

    // The Decisions group, by site, host and model — and no "agent" for it.
    let line = |host: &str, feature: &str| {
        overview
            .decisions
            .rows
            .iter()
            .find(|r| r.host == host && r.feature == feature)
            .unwrap_or_else(|| panic!("no {host}/{feature} line"))
    };
    let s1 = line(&id, "test");
    assert_eq!((s1.calls, s1.input_tokens, s1.output_tokens), (1, 40, 6));
    assert_eq!(s1.basis.as_deref(), Some("local"));
    assert_eq!(line(&id, "ticket-relevance").calls, 1);
    let chat = overview
        .decisions
        .rows
        .iter()
        .find(|r| r.endpoint.as_deref() == Some(ep_name.as_str()) && r.feature == "test")
        .expect("the chat Test's line");
    assert_eq!(chat.host, "providers");
    assert_eq!((chat.calls, chat.input_tokens), (3, 180));
    assert!((chat.cost.as_ref().unwrap().as_f64().unwrap() - 0.00126).abs() < 1e-9);
    assert!(
        overview
            .per_agent
            .iter()
            .all(|a| !serde_json::to_string(a).unwrap().contains("decide:")),
        "a decision is not an agent's turn"
    );
    // The route names them as the Decision models tab does.
    assert_eq!(cost_status, StatusCode::OK, "{cost_body}");
    let named = cost_body["decisions"]["rows"]
        .as_array()
        .and_then(|rs| {
            rs.iter()
                .find(|r| r["host"] == json!(id) && r["feature"] == json!("ticket-relevance"))
        })
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(named["hostLabel"], json!(host_label), "{named}");
    assert_eq!(
        named["featureLabel"],
        json!("Ticket-thread gate"),
        "{named}"
    );
}

#[tokio::test]
#[ignore = "needs a live dev database and redis (source ui/.env)"]
async fn a_decision_host_with_no_charge_is_unpriced_with_no_fix_and_no_alert() {
    let _serial = SERIAL.lock().await;
    let state = live_app_state().await;
    let pg = state.pg.clone();
    let saved = snapshot(&pg).await;
    cleanup(&pg).await;
    let cookie = minted_admin(&state).await;
    // A cloud decision host whose replies carry usage and no charge — booked
    // as the decision port books one (a cloud host cannot be a loopback
    // stand-in: its address would make it local).
    let host = format!(
        "live-unpriced-{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let books_as = format!("{DECISION_PREFIX}{host}");
    record_decision_usage(
        &pg,
        &DecisionUsage {
            caller: "decide:ticket-relevance".into(),
            endpoint: books_as.clone(),
            class: "cloud",
            provider: "requesty".into(),
            model: Some("gpt-6-luna".into()),
            counts: TokenCounts {
                prompt_tokens: 424,
                ..TokenCounts::default()
            },
            cost_usd: None,
            variant: None,
            generation_id: None,
            latency_ms: 950,
        },
    )
    .await
    .expect("the decision insert");
    let overview = cost_overview(&pg).await.expect("the overview");
    let (status, unpriced) = admin(&state, &cookie, "GET", "/api/cost/unpriced", None).await;
    let (refused_status, refused) = admin(
        &state,
        &cookie,
        "PUT",
        "/api/cost/prices",
        Some(json!({"endpoint": books_as, "model": "gpt-6-luna", "mode": "included"})),
    )
    .await;
    restore(&pg, saved).await;
    cleanup(&pg).await;

    assert_eq!(status, StatusCode::OK, "{unpriced}");
    let row = unpriced["unpriced"]
        .as_array()
        .and_then(|rs| rs.iter().find(|r| r["endpoint"] == json!(books_as)))
        .cloned()
        .unwrap_or(Value::Null);
    assert_eq!(row["reason"]["code"], json!("decision_host"), "{row}");
    assert_eq!(row["decisionHost"], json!(host), "{row}");
    assert_eq!(row["tokens"], json!(424));
    // Counted as unpriced, and as a decision host's — which the alert, whose
    // fix is a price, leaves out.
    assert!(overview.totals.unpriced_decision_tokens >= 424);
    assert!(overview.totals.unpriced_cloud_tokens >= overview.totals.unpriced_decision_tokens);
    let line = overview
        .decisions
        .rows
        .iter()
        .find(|r| r.host == host)
        .expect("its Decisions line");
    assert_eq!((line.cost.as_ref(), line.unpriced_tokens), (None, 424));
    // And the route refuses to price it, as the list says.
    assert_eq!(refused_status, StatusCode::BAD_REQUEST, "{refused}");
}
