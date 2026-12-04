// SHADOW MODE's round trip, against a real database.
//
// WHY THIS NEEDS A LIVE DATABASE AND THE UNIT TESTS DO NOT. The pure half of
// `shadow` — how an answer renders, what counts as agreement — is settled in
// the crate's own tests with no database anywhere near them. What those cannot
// reach is the half that only exists in Postgres: the insert's eleven binds
// against the column types the migration actually created, and the aggregate's
// `filter`/`percentile_disc` arithmetic. A `try_get::<Option<i32>>` against a
// column the migration made `real`, or an `avg(certainty) filter (where agreed
// = false)` that quietly counts the rows where `agreed` is NULL, are both
// invisible to a unit test and both change the number a person reads before
// switching a site over to a model.
//
// THE ROW SET IS THE POINT. Five agreements, three disagreements, and two
// SILENCES — comparisons where the port answered nothing at all. The silences
// are what the shape is for: they belong in `compared` and not in `answered`,
// and they must not drag the disagreement certainty toward zero by being
// averaged in as `agreed = false`. SQL's NULL comparison is what keeps them
// out, which is exactly the kind of thing worth pinning rather than believing.

use talaria_decide::shadow::{self, Compare, noul_agrees};
use talaria_decide::{Answer, Ask, Judgment, Question};

use super::support;

/// A site id per test, and that is not tidiness. Cargo runs the tests in a
/// module on parallel threads, so two tests sharing one site id interleave
/// their writes and each reads the other's rows — which is precisely how the
/// first run of this file failed, reporting 11 comparisons where it wrote 10.
/// CI's module-by-module split keeps FILES off each other's rows; within a
/// file the ids have to do it.
const SITE_LEDGER: &str = "test:decide-shadow-ledger";
const SITE_UNCAL: &str = "test:decide-shadow-uncalibrated";
const SITE_OFF: &str = "test:decide-shadow-off";
const SITE_FORGET: &str = "test:decide-shadow-forget";

fn judgment(p: f64, calibrated: bool, latency_ms: u64) -> Judgment {
    Judgment {
        answer: Answer::Noul(p),
        calibrated,
        provider: "test-provider".into(),
        model: Some("test-model".into()),
        latency_ms,
        // Usage as a provider reports it. Carried here so the ledger's
        // cost columns are exercised against a real Postgres rather than
        // only against the unit tests' in-memory shapes.
        tokens_in: Some(120),
        tokens_out: Some(12),
        fanned: 1,
    }
}

fn compare_for(site: &'static str, baseline: &str) -> Compare {
    Compare {
        site,
        subject_ref: Some("TEST-1".into()),
        baseline: baseline.into(),
        agrees: noul_agrees,
    }
}

#[tokio::test]
#[ignore = "needs a live dev database (DATABASE_URL)"]
async fn the_shadow_ledger_counts_silences_in_compared_but_never_in_answered() {
    let pg = support::pg().await;
    sqlx::query("delete from decide_shadow where site = $1")
        .bind(SITE_LEDGER)
        .execute(&pg)
        .await
        .expect("a clean slate for this site");

    // Five the port got right, by the gate's own reading of agreement.
    // DISTINCT LATENCIES ON PURPOSE: the first draft gave all five the same
    // 110ms, which made the median 110 and the assertion unable to tell a
    // working percentile from a constant. Eight distinct values make the
    // expected p50/p99 readable off the list.
    for (p, baseline, ms) in [
        (0.93, "true", 120),
        (0.88, "true", 98),
        (0.07, "false", 110),
        (0.71, "true", 140),
        (0.12, "false", 101),
    ] {
        shadow::record(
            &pg,
            &compare_for(SITE_LEDGER, baseline),
            Some(&judgment(p, true, ms)),
        )
        .await;
    }
    // Three disagreements: two confident, one right at the coin flip. Their
    // certainties are 0.82, 0.92 and 0.04 — mean 0.5933… — and that mean is
    // the number the panel shows.
    shadow::record(
        &pg,
        &compare_for(SITE_LEDGER, "true"),
        Some(&judgment(0.09, true, 115)),
    )
    .await;
    shadow::record(
        &pg,
        &compare_for(SITE_LEDGER, "true"),
        Some(&judgment(0.04, true, 480)),
    )
    .await;
    shadow::record(
        &pg,
        &compare_for(SITE_LEDGER, "false"),
        Some(&judgment(0.52, true, 130)),
    )
    .await;
    // Two silences: the port answered nothing.
    shadow::record(&pg, &compare_for(SITE_LEDGER, "true"), None).await;
    shadow::record(&pg, &compare_for(SITE_LEDGER, "true"), None).await;

    let report = shadow::shadow_report(&pg).await;
    let site = report
        .iter()
        .find(|s| s.site == SITE_LEDGER)
        .expect("the site this test wrote appears in the report");

    assert_eq!(site.compared, 10, "every attempt, including the silences");
    assert_eq!(site.answered, 8, "only the comparisons the port replied to");
    assert_eq!(site.agreed, 5);
    assert_eq!(site.calibrated, 8);
    // percentile_disc picks a value that IS in the set, so these are real
    // observed latencies rather than interpolations. Sorted, the eight
    // answered calls are 98, 101, 110, 115, 120, 130, 140, 480.
    assert_eq!(site.p50_ms, Some(115));
    assert_eq!(site.p99_ms, Some(480));
    assert_eq!(site.provider.as_deref(), Some("test-provider"));
    assert!(site.newest.is_some(), "the timestamp decodes as text");

    // ── COST AND MODELS, against a real Postgres ────────────────────────────
    //
    // These columns exist because the port's calls never reach the token
    // ledger, so the panel is the only place a site's spend is visible. The
    // unit tests pin the SHAPE; this pins that the numbers survive a round
    // trip through the database, which is where an `integer` column and a
    // `u32` field get to disagree.
    assert_eq!(
        site.judgments, 8,
        "rows carrying one probability — the denominator for the uncalibrated warning,          and NOT `answered + acted`"
    );
    assert_eq!(
        site.metered, 8,
        "the eight answered calls each reported usage; the two silences reported none"
    );
    assert_eq!(
        site.tokens_in,
        8 * 120,
        "every answered judgment carried 120 billable input tokens"
    );
    assert_eq!(
        site.acted, 0,
        "nothing was acted on here — these are all comparisons"
    );
    // One model answered, so there is no confound to warn about. The tally is
    // what makes a silent alias rollover visible at all.
    assert_eq!(site.models.len(), 1, "{:?}", site.models);
    assert_eq!(site.models[0].model, "test-model");
    assert_eq!(site.models[0].judgments, 8);

    // THE ASSERTION THIS FILE EXISTS FOR. (0.82 + 0.92 + 0.04) / 3 = 0.5933…
    // If the two silences were being averaged in as disagreements, this would
    // come out at 0.356 — a provider that looks far more filterable than it is.
    let mean = site
        .mean_certainty_when_disagreed
        .expect("three disagreements have a mean certainty");
    assert!(
        (mean - 0.593_333).abs() < 1e-3,
        "disagreement certainty averaged over the real disagreements only, got {mean}"
    );

    sqlx::query("delete from decide_shadow where site = $1")
        .bind(SITE_LEDGER)
        .execute(&pg)
        .await
        .expect("the test cleans up after itself");
}

#[tokio::test]
#[ignore = "needs a live dev database (DATABASE_URL)"]
async fn an_uncalibrated_answer_is_recorded_as_an_answer_without_a_confidence() {
    let pg = support::pg().await;
    let site_rows = |pg: sqlx::PgPool| async move {
        sqlx::query_as::<_, (i64, i64, Option<f64>)>(
            "select count(*)::bigint, count(certainty)::bigint, max(certainty)::float8 \
               from decide_shadow where site = $1",
        )
        .bind(SITE_UNCAL)
        .fetch_one(&pg)
        .await
        .expect("the probe query runs")
    };
    sqlx::query("delete from decide_shadow where site = $1")
        .bind(SITE_UNCAL)
        .execute(&pg)
        .await
        .expect("a clean slate");

    // A chat endpoint that dropped `logprobs`: a usable answer with no
    // distribution behind it. `certainty` is still written — it is the
    // ANSWER's own arithmetic — and `calibrated` is what tells a reader not
    // to trust it. Those are different columns on purpose: collapsing them
    // would lose the ability to say "it answered, and the number is not real".
    shadow::record(
        &pg,
        &compare_for(SITE_UNCAL, "false"),
        Some(&judgment(0.0, false, 90)),
    )
    .await;

    let (rows, with_certainty, _) = site_rows(pg.clone()).await;
    assert_eq!(rows, 1);
    assert_eq!(with_certainty, 1, "the answer's own certainty is recorded");

    let report = shadow::shadow_report(&pg).await;
    let site = report
        .iter()
        .find(|s| s.site == SITE_UNCAL)
        .expect("the site");
    assert_eq!(site.answered, 1);
    assert_eq!(
        site.calibrated, 0,
        "and it is counted as uncalibrated, which is what gates the threshold"
    );

    sqlx::query("delete from decide_shadow where site = $1")
        .bind(SITE_UNCAL)
        .execute(&pg)
        .await
        .expect("cleanup");
}

/// Rows one measurement left: `site`, narrowed to one subject.
async fn rows_for(pg: &sqlx::PgPool, site: &str, subject: &str) -> (i64, i64) {
    sqlx::query_as::<_, (i64, i64)>(
        "select count(*)::bigint, count(port_answer)::bigint \
           from decide_shadow where site = $1 and subject_ref = $2",
    )
    .bind(site)
    .bind(subject)
    .fetch_one(pg)
    .await
    .expect("the probe query runs")
}

/// `compare` is detached by design, so its row (or its absence) is read after
/// the task has had time to land. Polled rather than slept: a present row ends
/// the wait at once, and an absent one is checked for the whole window.
async fn compared_rows(pg: &sqlx::PgPool, subject: &str, expect_one: bool) -> (i64, i64) {
    let mut got = rows_for(pg, SITE_OFF, subject).await;
    for _ in 0..40 {
        if expect_one && got.0 > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        got = rows_for(pg, SITE_OFF, subject).await;
    }
    got
}

#[tokio::test]
#[ignore = "needs a live dev database (DATABASE_URL)"]
async fn an_off_port_records_nothing_and_a_chosen_but_broken_one_records_its_silences() {
    // THE CENSUS ON AN UNTOUCHED INSTALL. With no decision model chosen, a
    // measuring site used to write a silence row per call, so every site read
    // "silent on N of N" on an install that never switched the port on. Off
    // now writes nothing — and a provider that IS chosen but cannot answer
    // (here `jev` with no key) still writes its silences, because that census
    // is the operator's only sign that the choice is broken.
    let state = support::app_state().await;
    let pg = state.pg.clone();
    let http = talaria_retrieval_http::real_http();
    // A dev database's own choice is put back afterwards, whatever it was.
    let saved = talaria_settings::try_get_setting(&pg, "decide_config")
        .await
        .expect("the settings read runs");

    let run = |tag: &str| format!("test-off-{tag}-{}", uuid::Uuid::new_v4());
    let enough = |run_id: String| {
        let (state, http) = (state.clone(), http.clone());
        async move {
            talaria_decide::enough::enough_now(
                &state,
                &http,
                &run_id,
                "is postgres 17 faster than 16",
                None,
                &["a finding with a citation".to_string()],
                1,
                3,
                "brief",
            )
            .await
        }
    };
    let compare = |subject: &str| {
        shadow::compare(
            &state,
            Compare {
                site: SITE_OFF,
                subject_ref: Some(subject.to_string()),
                baseline: "true".into(),
                agrees: noul_agrees,
            },
            Ask::new(serde_json::json!({"ticket": "the deploy is failing"}))
                .q("q", Question::noul("is this urgent")),
        )
    };

    // ── OFF: the switch itself, and the row's absence (which reads as off).
    talaria_settings::set_setting(
        &pg,
        "decide_config",
        &serde_json::json!({"provider": "off"}),
    )
    .await
    .expect("the config writes");
    let off_run = run("enough");
    let off_acted = enough(off_run.clone()).await;
    let off_enough = rows_for(&pg, talaria_decide::enough::SITE, &off_run).await;
    let off_subject = run("compare");
    compare(&off_subject);
    let off_compare = compared_rows(&pg, &off_subject, false).await;
    sqlx::query("delete from app_settings where key = 'decide_config'")
        .execute(&pg)
        .await
        .expect("the config row goes");
    // The port reads its row through the settings serve window, and a raw
    // delete does not drop it: without this the absent case would read the
    // off row still in the window.
    talaria_settings::forget_hot("decide_config");
    let absent_run = run("absent");
    let _ = enough(absent_run.clone()).await;
    let absent_enough = rows_for(&pg, talaria_decide::enough::SITE, &absent_run).await;
    let absent_subject = run("compare-absent");
    compare(&absent_subject);
    let absent_compare = compared_rows(&pg, &absent_subject, false).await;

    // ── CHOSEN AND BROKEN: jev with no key. No request can be sent, and the
    // census must still show every call that came back with nothing.
    talaria_settings::set_setting(
        &pg,
        "decide_config",
        &serde_json::json!({"provider": "jev", "model": "jev-latest"}),
    )
    .await
    .expect("the config writes");
    let broken_run = run("broken");
    let broken_acted = enough(broken_run.clone()).await;
    let broken_enough = rows_for(&pg, talaria_decide::enough::SITE, &broken_run).await;
    let broken_subject = run("compare-broken");
    compare(&broken_subject);
    let broken_compare = compared_rows(&pg, &broken_subject, true).await;

    // Put everything back BEFORE asserting, so a failure leaves the database
    // as it found it.
    match saved {
        Some(v) => talaria_settings::set_setting(&pg, "decide_config", &v)
            .await
            .expect("the saved config goes back"),
        None => {
            sqlx::query("delete from app_settings where key = 'decide_config'")
                .execute(&pg)
                .await
                .expect("the config row goes");
        }
    }
    sqlx::query("delete from decide_shadow where subject_ref like 'test-off-%'")
        .execute(&pg)
        .await
        .expect("the test cleans up after itself");

    assert!(!off_acted, "an off port never ends a run early");
    assert_eq!(off_enough, (0, 0), "off: research-enough wrote nothing");
    assert_eq!(off_compare, (0, 0), "off: compare wrote nothing");
    assert_eq!(absent_enough, (0, 0), "an absent row is off too");
    assert_eq!(
        absent_compare,
        (0, 0),
        "and compare writes nothing for it either"
    );
    assert!(!broken_acted, "a silence never ends a run early");
    assert_eq!(
        broken_enough,
        (1, 0),
        "a chosen provider that cannot answer leaves one silence per call"
    );
    assert_eq!(broken_compare, (1, 0), "and so does compare");
}

// THE UPGRADE FORGETS WHAT AN OFF PORT WROTE. The previous release wrote a
// silence per research round and per ticket message on an install that never
// chose a decision model, and those rows outlive the code that wrote them:
// the census counts every row there is. The migration that removes them is
// run here, read out of pg.ts verbatim, over rows seeded the way that release
// stored them — and only where the stored choice is off, because a chosen
// model's silences are its census.
//
// ONE TRANSACTION PER CASE, ROLLED BACK. The statement keys on the global
// decide_config row, which the test above switches on and off on a parallel
// thread; inside a transaction neither sees the other's choice. It is
// narrowed to this test's site for the same reason: the ledger test's
// silences are real rows on another thread. The census groups by site, so a
// site left with no rows is a site it does not list.
#[tokio::test]
#[ignore = "needs a live dev database (DATABASE_URL)"]
async fn the_upgrade_forgets_an_off_ports_silences_and_keeps_a_chosen_ones() {
    let pg = support::pg().await;
    let forget = format!(
        "{} and site = $1",
        support::migration_holding("delete from decide_shadow")
    );
    for (config, kept) in [
        // Never chosen: no row at all.
        (None, false),
        (Some(serde_json::json!({"provider": "off"})), false),
        // A hand-edit nobody can parse, and an id this build does not know,
        // both read as off.
        (Some(serde_json::json!("not a config")), false),
        (Some(serde_json::json!({"provider": "nonsense"})), false),
        // Chosen, here with no key: its silences are the census.
        (
            Some(serde_json::json!({"provider": "jev", "model": "jev-latest"})),
            true,
        ),
    ] {
        let mut tx = pg.begin().await.expect("a transaction");
        sqlx::query("delete from app_settings where key = 'decide_config'")
            .execute(&mut *tx)
            .await
            .expect("the config row goes");
        if let Some(v) = &config {
            sqlx::query(
                "insert into app_settings (key, value) values ('decide_config', $1) \
                 on conflict (key) do update set value = excluded.value",
            )
            .bind(v)
            .execute(&mut *tx)
            .await
            .expect("the config writes");
        }
        // A silence, an answered comparison and a decision the site acted on.
        sqlx::query(
            "insert into decide_shadow (site, subject_ref, baseline, port_answer, provider, agreed) \
             values ($1, 'TEST-1', 'true', null, '', null), \
                    ($1, 'TEST-2', 'true', 'true', 'test-provider', true), \
                    ($1, 'TEST-3', '', 'false', 'test-provider', null)",
        )
        .bind(SITE_FORGET)
        .execute(&mut *tx)
        .await
        .expect("the previous release's rows");
        sqlx::query(sqlx::AssertSqlSafe(forget.clone()))
            .bind(SITE_FORGET)
            .execute(&mut *tx)
            .await
            .expect("the migration runs");
        let left: (i64, i64, i64) = sqlx::query_as(
            "select count(*) filter (where port_answer is null)::bigint, \
                    count(*) filter (where port_answer is not null and baseline <> '')::bigint, \
                    count(*) filter (where baseline = '')::bigint \
               from decide_shadow where site = $1",
        )
        .bind(SITE_FORGET)
        .fetch_one(&mut *tx)
        .await
        .expect("the probe query runs");
        tx.rollback().await.expect("nothing this test wrote stays");
        assert_eq!(
            left,
            (i64::from(kept), 1, 1),
            "{config:?}: the silence {} and every answer stays",
            if kept { "stays" } else { "goes" }
        );
    }
}
