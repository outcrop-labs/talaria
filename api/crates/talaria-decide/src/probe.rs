// TEST — the fixed questions a host is asked to show what it can answer, one
// per primitive its wire's sheet claims, run by the SERVER and kept under
// `app_settings.decide_probe` so a refresh or a dropped connection never loses
// a result.
//
// SERVER-OWNED. The route spawns the probe as a task and awaits its handle,
// so the usual case answers inline — and a client that goes away cancels only
// its wait, never the task. The task writes `running` first and the result
// last; a reader of a `running` entry left by an earlier boot of the api, or
// one older than its own deadline (the time budget per primitive asked, plus
// slack), reads `interrupted` — never "Testing" forever.
//
// THE QUESTIONS HAVE ANSWERS A PERSON CAN CHECK. One message, a duplicate
// charge someone wants back today: does it ask for a refund (yes), which team
// should take it (billing), and how upset is the writer (well up the scale).
// A host answering those far off is answering a different question than we
// think we are asking — the misconfiguration a 200 would otherwise hide. They
// share one state, so a host that fans out answers all three in one request
// and a classifier answers them one at a time.
//
// WHAT IS KEPT IS QUOTED: every refusal's words pass through the gateway's
// one quote (`quote_refusal`, with the key the request carried) before the
// row is written — a durable row, and an error can echo a key.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde_json::{Map, Value, json};
use talaria_gateway::params::now_ms;
use talaria_gateway::provider::quote_refusal;
use talaria_gateway::settings::{get_setting, update_setting_locked};
use talaria_retrieval_http::HttpFetch;
use talaria_state::AppState;

use crate::config::{DecideState, Pick, sheet};
use crate::hosts::target;
use crate::wire;
use crate::{Answer, Ask, Judgment, NoAnswer, Opt, Question};

pub const PROBE_KEY: &str = "decide_probe";

/// At most this many results are kept; the oldest goes first.
pub const MAX_PROBES: usize = 50;

/// Added to a running probe's budget before a reader calls it interrupted.
const SLACK_MS: i64 = 10_000;

/// THIS PROCESS'S BOOT, as a probe entry records it: a `running` entry from
/// another boot was cut off by the restart, whatever its clock says.
pub fn boot_epoch() -> &'static str {
    static BOOT: OnceLock<String> = OnceLock::new();
    BOOT.get_or_init(|| format!("{}-{}", now_ms(), std::process::id()))
}

/// The key one Test is kept under: host, endpoint (built-in host only),
/// model.
pub fn probe_key(pick: &Pick) -> String {
    format!(
        "{}|{}|{}",
        pick.host,
        pick.endpoint.as_deref().unwrap_or(""),
        pick.model.as_deref().unwrap_or("")
    )
}

/// The three questions, by primitive, over the one state they share —
/// booked in the token ledger as the Test's (`meter::TEST`), never a site's.
pub fn probe_ask(primitives: &[&str]) -> Ask {
    let mut ask = Ask::new(json!({
        "message": "I was charged twice for this month's subscription and my card is now over its limit. I need the duplicate charge refunded today.",
    }))
    .site(crate::meter::TEST);
    for p in primitives {
        ask = match *p {
            "noul" => ask.q(
                "noul",
                Question::noul_meaning(
                    "Does the message ask for money back?",
                    "the writer asks for a refund or for a charge to be reversed",
                    "the writer asks for something else",
                ),
            ),
            "choice" => ask.q(
                "choice",
                Question::choice(
                    "Which team should handle this message?",
                    vec![
                        Opt::new("billing", "payments, charges, invoices or subscriptions"),
                        Opt::new("technical", "bugs, errors or integration problems"),
                        Opt::new("sales", "pricing questions or buying more seats"),
                    ],
                ),
            ),
            "score" => ask.q(
                "score",
                Question::score(
                    "How upset is the writer of this message?",
                    vec![
                        "calm, a routine request".into(),
                        "annoyed, but patient".into(),
                        "upset, and needs it fixed now".into(),
                    ],
                ),
            ),
            _ => ask,
        };
    }
    ask
}

/// One primitive's outcome as the result shows it. `latencyMs` is the time
/// of the request that answered it; `fanned` is how many answers that one
/// request gave, so a time shared by several says so where it is shown.
fn answered(j: &Judgment) -> Value {
    let answer = match &j.answer {
        Answer::Noul(p) => json!(p),
        Answer::Choice { id, .. } => json!(id),
        Answer::Score { position, .. } => json!(position),
    };
    json!({
        "answered": true,
        "calibrated": j.calibrated,
        "answer": answer,
        "certainty": j.certainty(),
        "latencyMs": j.latency_ms,
        "fanned": j.fanned,
        "model": j.model,
    })
}

fn silent(e: &NoAnswer, key: Option<&str>) -> Value {
    let mut m = Map::new();
    m.insert("answered".into(), json!(false));
    m.insert("kind".into(), json!(e.kind()));
    if let NoAnswer::Refused { status, .. } = e {
        m.insert("status".into(), json!(status));
    }
    m.insert("message".into(), json!(words(e, key)));
    Value::Object(m)
}

/// A refusal's words, as they are kept: the endpoint's own for a refusal or a
/// decline, our sentence for the rest — quoted either way.
fn words(e: &NoAnswer, key: Option<&str>) -> String {
    let said = match e {
        NoAnswer::Refused { message, .. } => message.clone(),
        NoAnswer::Declined(w) if !w.trim().is_empty() => w.clone(),
        other => other.sentence(),
    };
    quote_refusal(&said, key)
}

/// FOLD ONE TEST'S ANSWERS INTO ITS RESULT — pure. `asked` is the primitives
/// in the order they were asked; `got` is each one's answer or why there was
/// none.
pub fn fold(
    asked: &[&str],
    got: &BTreeMap<String, Result<Judgment, NoAnswer>>,
    requested_model: Option<&str>,
    latency_ms: u64,
    key: Option<&str>,
) -> Value {
    let mut outcomes = Map::new();
    let mut model: Option<String> = None;
    let mut first_refusal: Option<&NoAnswer> = None;
    for p in asked {
        let outcome = match got.get(*p) {
            Some(Ok(j)) => {
                model = model.or_else(|| j.model.clone());
                answered(j)
            }
            Some(Err(e)) => {
                first_refusal = first_refusal.or(Some(e));
                silent(e, key)
            }
            None => silent(&NoAnswer::Unreadable, key),
        };
        outcomes.insert((*p).to_string(), outcome);
    }
    let ok = got.values().any(Result::is_ok);
    let mut out = Map::new();
    out.insert("ok".into(), json!(ok));
    out.insert(
        "model".into(),
        json!(model.or_else(|| requested_model.map(String::from))),
    );
    out.insert("latencyMs".into(), json!(latency_ms));
    out.insert("outcomes".into(), Value::Object(outcomes));
    if !ok && let Some(e) = first_refusal {
        let mut r = Map::new();
        r.insert("kind".into(), json!(e.kind()));
        if let NoAnswer::Refused { status, .. } = e {
            r.insert("status".into(), json!(status));
        }
        r.insert("message".into(), json!(words(e, key)));
        out.insert("refusal".into(), Value::Object(r));
    }
    Value::Object(out)
}

/// RUN ONE TEST of a pick: every primitive its wire serves, in one ask when
/// the wire fans out, one at a time when it does not.
pub async fn run(state: &AppState, http: &HttpFetch, s: &DecideState, pick: &Pick) -> Value {
    let started = std::time::Instant::now();
    let t = match target(state, s, pick).await {
        Ok(t) => t,
        Err(e) => {
            // Nothing could be asked: the whole result is the reason.
            let mut got = BTreeMap::new();
            got.insert("noul".to_string(), Err(e));
            let mut v = fold(&["noul"], &got, pick.model.as_deref(), 0, None);
            v["outcomes"] = json!({});
            return v;
        }
    };
    let sh = sheet(t.wire);
    let asked: Vec<&str> = sh.primitives.to_vec();
    let mut got: BTreeMap<String, Result<Judgment, NoAnswer>> = BTreeMap::new();
    if sh.fans_out {
        let ask = probe_ask(&asked);
        match wire::dispatch(state, http, &t, &ask).await {
            Ok(mut answers) => {
                for p in &asked {
                    let r = answers.remove(*p).ok_or(NoAnswer::Unreadable);
                    got.insert((*p).to_string(), r);
                }
            }
            Err(e) => {
                for p in &asked {
                    got.insert((*p).to_string(), Err(e.clone()));
                }
            }
        }
    } else {
        for p in &asked {
            let ask = probe_ask(&[*p]);
            let r = wire::dispatch(state, http, &t, &ask)
                .await
                .and_then(|mut a| a.remove(*p).ok_or(NoAnswer::Unreadable));
            got.insert((*p).to_string(), r);
        }
    }
    let latency = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    fold(&asked, &got, t.model.as_deref(), latency, t.key.as_deref())
}

// ── Keeping results ──────────────────────────────────────────────────────────

/// Every kept result, by key, as stored.
pub async fn stored(pg: &sqlx::PgPool) -> Map<String, Value> {
    match get_setting(pg, PROBE_KEY, json!({})).await {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// When an entry was last touched: its result's time, else its start.
fn stamp(v: &Value) -> i64 {
    v.get("at")
        .or_else(|| v.get("startedAt"))
        .and_then(Value::as_i64)
        .unwrap_or(0)
}

/// Put one entry and keep the newest `MAX_PROBES` — pure.
pub fn put(all: &mut Map<String, Value>, key: &str, entry: Value) {
    all.insert(key.to_string(), entry);
    while all.len() > MAX_PROBES {
        let Some(oldest) = all
            .iter()
            .min_by_key(|(_, v)| stamp(v))
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        all.remove(&oldest);
    }
}

async fn write(pg: &sqlx::PgPool, f: impl FnOnce(&mut Map<String, Value>)) {
    let result = update_setting_locked(pg, PROBE_KEY, json!({}), |v| {
        if !v.is_object() {
            *v = json!({});
        }
        if let Some(all) = v.as_object_mut() {
            f(all);
        }
        Ok(())
    })
    .await;
    if let Err(e) = result {
        tracing::warn!("decide: a Test result was not kept: {e}");
    }
}

/// The entry a starting Test writes: when it started, under which boot, and
/// when a reader may call it interrupted.
pub fn running_entry(now: i64, budget_ms: i64) -> Value {
    json!({
        "state": "running",
        "startedAt": now,
        "boot": boot_epoch(),
        "deadline": now + budget_ms + SLACK_MS,
    })
}

/// How long a Test may honestly take: the time budget once per primitive the
/// wire asks one at a time, once for a wire that asks them together.
pub fn budget_ms(s: &DecideState) -> i64 {
    (s.timeout() as i64).saturating_mul(3)
}

pub async fn mark_running(pg: &sqlx::PgPool, key: &str, budget_ms: i64) {
    let entry = running_entry(now_ms(), budget_ms);
    write(pg, |all| put(all, key, entry)).await;
}

pub async fn finish(pg: &sqlx::PgPool, key: &str, started_at: i64, result: &Value) {
    let mut entry = result.clone();
    if let Some(o) = entry.as_object_mut() {
        o.insert("state".into(), json!("done"));
        o.insert("startedAt".into(), json!(started_at));
        o.insert("at".into(), json!(now_ms()));
    }
    write(pg, |all| put(all, key, entry)).await;
}

/// Drop a removed host's kept results.
pub async fn forget_host(pg: &sqlx::PgPool, host: &str) {
    let prefix = format!("{host}|");
    write(pg, |all| all.retain(|k, _| !k.starts_with(&prefix))).await;
}

/// AN ENTRY AS A READER SEES IT — pure. A `running` entry written under
/// another boot, or past its deadline, reads `interrupted`: the task that
/// would have finished it is gone.
pub fn as_read(entry: &Value, now: i64, boot: &str) -> Value {
    let mut v = entry.clone();
    if v.get("state").and_then(Value::as_str) == Some("running") {
        let other_boot = v.get("boot").and_then(Value::as_str) != Some(boot);
        let late = v
            .get("deadline")
            .and_then(Value::as_i64)
            .is_none_or(|d| now > d);
        if (other_boot || late)
            && let Some(o) = v.as_object_mut()
        {
            o.insert("state".into(), json!("interrupted"));
        }
    }
    v
}

/// Every kept result, as a reader sees it.
pub async fn read_public(pg: &sqlx::PgPool) -> Value {
    let now = now_ms();
    let boot = boot_epoch();
    Value::Object(
        stored(pg)
            .await
            .iter()
            .map(|(k, v)| (k.clone(), as_read(v, now, boot)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ALL_WIRES, WIRE_PREDICT};

    fn j(answer: Answer, calibrated: bool) -> Judgment {
        Judgment {
            answer,
            calibrated,
            provider: "custom".into(),
            model: Some("dated-model".into()),
            latency_ms: 120,
            tokens_in: None,
            tokens_out: None,
            fanned: 3,
        }
    }

    #[test]
    fn the_probe_asks_one_question_per_primitive_its_wire_serves() {
        for w in ALL_WIRES {
            let ps = sheet(w).primitives;
            let ask = probe_ask(ps);
            assert_eq!(ask.questions.len(), ps.len(), "{w}");
            for p in ps {
                assert_eq!(ask.questions[*p].primitive(), *p, "{w}: {p}");
            }
            // Every question is one the port would send.
            assert!(
                crate::servable("probe", w, &probe_ask(&ps[..1])).is_ok(),
                "{w}"
            );
        }
        // A classifier is asked one at a time: the full ask is one it refuses.
        assert!(
            crate::servable(
                "probe",
                WIRE_PREDICT,
                &probe_ask(sheet(WIRE_PREDICT).primitives)
            )
            .is_err()
        );
        // The choice's right answer is an option it offers; the score has the
        // three levels the result reports on.
        let ask = probe_ask(&["choice", "score"]);
        // Booked as the Test's, never as a site's.
        assert_eq!(ask.site, Some(crate::meter::TEST));
        let Question::Choice { options, .. } = &ask.questions["choice"] else {
            panic!("a choice")
        };
        assert_eq!(options.len(), 3);
        assert!(options.iter().any(|o| o.id == "billing"));
        let Question::Score { levels, .. } = &ask.questions["score"] else {
            panic!("a score")
        };
        assert_eq!(levels.len(), 3);
    }

    #[test]
    fn outcomes_fold_answered_uncalibrated_declined_and_refused() {
        let mut got: BTreeMap<String, Result<Judgment, NoAnswer>> = BTreeMap::new();
        got.insert("noul".into(), Ok(j(Answer::Noul(0.97), true)));
        got.insert(
            "choice".into(),
            Ok(j(
                Answer::Choice {
                    id: "billing".into(),
                    probabilities: BTreeMap::new(),
                    confidence: 0.0,
                },
                false,
            )),
        );
        got.insert("score".into(), Err(NoAnswer::Declined(String::new())));
        let v = fold(&["noul", "choice", "score"], &got, Some("asked"), 300, None);
        assert_eq!(v["ok"], json!(true));
        assert_eq!(
            v["model"],
            json!("dated-model"),
            "the model the reply named"
        );
        assert_eq!(v["outcomes"]["noul"]["answer"], json!(0.97));
        assert_eq!(v["outcomes"]["noul"]["calibrated"], json!(true));
        // The answering request's time, and how many answers it gave — so a
        // time one request shared says so where it is shown.
        assert_eq!(v["outcomes"]["noul"]["latencyMs"], json!(120));
        assert_eq!(v["outcomes"]["noul"]["fanned"], json!(3));
        assert_eq!(v["outcomes"]["choice"]["answer"], json!("billing"));
        assert_eq!(v["outcomes"]["choice"]["calibrated"], json!(false));
        assert_eq!(v["outcomes"]["score"]["kind"], json!("declined"));
        assert_eq!(
            v["outcomes"]["score"]["message"],
            json!("The model declined to answer.")
        );
        assert!(v.get("refusal").is_none(), "something answered");

        // Nothing answered: the first refusal leads, in the host's own words.
        let refused = NoAnswer::Refused {
            status: 403,
            message: "Must supply an API key! Check your request and try again.".into(),
        };
        let mut got: BTreeMap<String, Result<Judgment, NoAnswer>> = BTreeMap::new();
        for p in ["noul", "choice", "score"] {
            got.insert(p.into(), Err(refused.clone()));
        }
        let v = fold(&["noul", "choice", "score"], &got, Some("asked"), 80, None);
        assert_eq!(v["ok"], json!(false));
        assert_eq!(v["model"], json!("asked"));
        assert_eq!(
            v["refusal"],
            json!({"kind": "refused", "status": 403, "message": "Must supply an API key! Check your request and try again."})
        );
        assert_eq!(v["outcomes"]["choice"]["status"], json!(403));
    }

    #[test]
    fn a_kept_refusal_never_carries_the_key_the_request_sent() {
        let key = format!("hostkey{}", "9".repeat(24));
        let mut got: BTreeMap<String, Result<Judgment, NoAnswer>> = BTreeMap::new();
        got.insert(
            "noul".into(),
            Err(NoAnswer::Refused {
                status: 401,
                message: format!("unknown key {key}"),
            }),
        );
        got.insert(
            "choice".into(),
            Err(NoAnswer::Unreachable(format!("refused at {key}"))),
        );
        let v = fold(&["noul", "choice"], &got, None, 0, Some(&key));
        let text = v.to_string();
        assert!(!text.contains(&key), "{text}");
        assert_eq!(v["refusal"]["message"], json!("unknown key [redacted key]"));
    }

    #[test]
    fn a_running_test_reads_interrupted_after_a_restart_or_past_its_deadline() {
        let entry = running_entry(1_000, 12_000);
        assert_eq!(entry["deadline"], json!(1_000 + 12_000 + SLACK_MS));
        let boot = boot_epoch();
        // This boot, inside the deadline: still testing.
        assert_eq!(as_read(&entry, 2_000, boot)["state"], json!("running"));
        // Past the deadline: interrupted.
        assert_eq!(
            as_read(&entry, 1_000 + 12_000 + SLACK_MS + 1, boot)["state"],
            json!("interrupted")
        );
        // Another boot: interrupted at once.
        assert_eq!(
            as_read(&entry, 2_000, "an-earlier-boot")["state"],
            json!("interrupted")
        );
        // An entry with no deadline at all is never "Testing" forever.
        assert_eq!(
            as_read(&json!({"state": "running", "boot": boot}), 2_000, boot)["state"],
            json!("interrupted")
        );
        // A finished entry is read as it is.
        let done = json!({"state": "done", "ok": true});
        assert_eq!(as_read(&done, i64::MAX, "x"), done);
    }

    #[test]
    fn at_most_fifty_results_are_kept_and_the_oldest_goes_first() {
        let mut all = Map::new();
        for i in 0..(MAX_PROBES as i64 + 5) {
            put(
                &mut all,
                &format!("h|e|m{i}"),
                json!({"state": "done", "at": 1_000 + i}),
            );
        }
        assert_eq!(all.len(), MAX_PROBES);
        for i in 0..5 {
            assert!(
                !all.contains_key(&format!("h|e|m{i}")),
                "m{i} was the oldest"
            );
        }
        assert!(all.contains_key(&format!("h|e|m{}", MAX_PROBES + 4)));
        assert_eq!(
            probe_key(&Pick {
                host: "providers".into(),
                endpoint: Some("e1".into()),
                model: Some("llama3:8b".into()),
            }),
            "providers|e1|llama3:8b"
        );
    }
}
