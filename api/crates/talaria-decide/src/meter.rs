// THE DECISION LEDGER — every HTTP request the decision port makes is one row
// of the token ledger, booked as source `decision`.
//
// WHY ONE ROW PER REQUEST. The request is what a host bills. A System One host
// answers every question of an ask in one request, so an ask that fanned out
// to three answers is ONE row with that request's usage — never three rows,
// and never the usage three times. A chat host answers one question per
// request, so the same three questions are three requests and three rows,
// each with its own usage and its own time. A classifier answers one question
// per ask. Every wire, the same rule: count requests, not answers.
//
// WHAT IS BOOKED: who asked (the site, or `test` for an admin's Test), which
// host and preset, the model, the reply's own usage and charge, and the
// request's time. Every real request is booked — a site's call, a shadow
// comparison (it is a real request too) and a Test — because they all reach
// the one place every request is made, `wire::dispatch`.
//
// WHAT IS NEVER BOOKED: the state that was judged, a question, a key, or any
// ticket or message text. The row is built from the target and the reply's
// usage block and self-description only (`row`), and the reply's own words
// are kept only where they read as an id and repeat nothing the request said
// (`Said`): a host that echoes the text it judged into its model, provider or
// id field gets nothing booked for that field.
//
// WHICH MODEL. An added decision host's row names the model its reply named
// (an alias such as `jev-latest` is a question; the reply is the answer). A
// pick on Your language models is that endpoint's chat call, and the relay
// books a chat call under the id it SENT — which is what an admin's price, an
// "included in a plan" and an exact published price are all keyed by — so
// that row names the id sent too, never the dated id an OpenAI-style reply
// gives back (`gpt-4o` answered as `gpt-4o-2024-08-06`).
//
// WHEN NOTHING IS BOOKED: a request that never got a reply (unreachable, past
// its time budget, a non-2xx — no host has been seen putting usage on one)
// books nothing; it billed nothing anyone reported. A 2xx that is a refusal
// in its own words books a row only when its body reports usage or a charge.
//
// PRICED, NOT CAPPED. The ledger prices the row by the precedence every row
// gets (talaria-gateway `usage.rs`, the priced view): $0 on a host you run,
// the provider's own charge (OpenRouter's `usage.cost` on every decision
// reply, Vercel AI Gateway's `provider_metadata.gateway.cost`), and, for a
// pick on Your language models, that endpoint's prices exactly as for its
// chat calls. No LLM budget counts a decision row (the owner's call:
// metered, not capped).

use serde_json::Value;
use sqlx::PgPool;
use talaria_gateway::usage::{
    DECISION_PREFIX, DecisionUsage, normalize_usage, record_decision_usage, reported_spend,
};

use crate::config::{BUILTIN_HOST, DecideState, meta_of};
use crate::hosts::Target;
use crate::sites::def_of;
use crate::{Ask, Question};

/// The site an admin's Test is booked under.
pub const TEST: &str = "test";

/// The site an ask that named none is booked under — every production call
/// names its own, so this on the cost page is a call site to fix.
pub const UNATTRIBUTED: &str = "unattributed";

/// The longest reply-supplied id the ledger keeps.
const ID_MAX: usize = 200;

/// The longest serving-provider name the ledger keeps — the one reply field
/// that may hold spaces ("Google AI Studio"), so the one held shortest.
const VARIANT_MAX: usize = 64;

/// The shortest text `Said` compares: anything shorter ("no", "bug") is in
/// too many ids to mean the request was echoed, and names nothing anyone
/// could read back.
const SAID_MIN: usize = 4;

/// WHAT THE REQUEST SAID — every string of the ask it carried, as it was sent
/// (sealed: `wire::sealed`): the state's string leaves and each question's
/// words (its instructions, its yes and no, its options' descriptions, its
/// levels). Option and question ids are code, never the judged text, and are
/// left out. No field of a row may repeat any of it.
#[derive(Debug, Clone, Default)]
pub struct Said(Vec<String>);

impl Said {
    /// The words of `sent` — the ask exactly as the request carried it.
    pub fn of(sent: &Ask) -> Said {
        let mut out = Vec::new();
        leaves(&sent.state, &mut out);
        for q in sent.questions.values() {
            match q {
                Question::Noul {
                    instructions,
                    yes_no,
                } => {
                    out.push(instructions.clone());
                    if let Some((y, n)) = yes_no {
                        out.extend([y.clone(), n.clone()]);
                    }
                }
                Question::Choice {
                    instructions,
                    options,
                } => {
                    out.push(instructions.clone());
                    out.extend(options.iter().map(|o| o.description.clone()));
                }
                Question::Score {
                    instructions,
                    levels,
                } => {
                    out.push(instructions.clone());
                    out.extend(levels.iter().cloned());
                }
            }
        }
        out.retain(|s| s.trim().chars().count() >= SAID_MIN);
        // Compared without regard to case: an echo in other letters is
        // still the request's text.
        Said(out.iter().map(|s| s.trim().to_lowercase()).collect())
    }

    /// DOES `field` REPEAT THE REQUEST? It does when it holds one of the
    /// request's strings whole (a host echoing a short state value, or a
    /// whole message, into its `provider`), or when it is itself a piece of
    /// one (an echo cut short). Both are matched on word boundaries, so a
    /// model id that a ticket merely mentions in passing is matched only
    /// where it stands as a word of its own — and then the field is not
    /// booked (the model asked for is booked instead).
    fn echoes(&self, field: &str) -> bool {
        let field = field.to_lowercase();
        let long_enough = field.chars().count() >= SAID_MIN;
        self.0
            .iter()
            .any(|said| holds(&field, said) || (long_enough && holds(said, &field)))
    }
}

/// Every string leaf of a JSON value. Keys are field names a call site chose
/// (`ticket`, `findings`), not judged text.
fn leaves(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(items) => items.iter().for_each(|i| leaves(i, out)),
        Value::Object(o) => o.values().for_each(|x| leaves(x, out)),
        _ => {}
    }
}

/// Whether `hay` holds `needle` as a word of its own: no letter or digit
/// right before or right after it.
fn holds(hay: &str, needle: &str) -> bool {
    !needle.is_empty()
        && hay.match_indices(needle).any(|(i, _)| {
            let before = hay[..i].chars().next_back();
            let after = hay[i + needle.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
}

/// What no field of a row may hold: the key the request carried, and
/// anything the request said.
struct Never<'a> {
    key: Option<&'a str>,
    said: &'a Said,
}

/// A reply's own word for something — its model, its serving provider, its
/// request id — kept only while it reads as one: printable, at most `max`
/// characters, (unless `spaces`) one word, never holding the key the request
/// carried, and repeating nothing the request said. A host that echoed the
/// judged text or the bearer into one of these fields gets nothing booked
/// for it.
fn id_like(s: Option<&str>, spaces: bool, max: usize, never: &Never) -> Option<String> {
    let s = s?.trim();
    let ok = !s.is_empty()
        && s.chars().count() <= max
        && s.chars()
            .all(|c| !c.is_control() && (spaces || !c.is_whitespace()))
        && never.key.is_none_or(|k| {
            k.is_empty() || !s.to_ascii_lowercase().contains(&k.to_ascii_lowercase())
        })
        && !never.said.echoes(s);
    ok.then(|| s.to_string())
}

/// DOES THIS REPLY BOOK A ROW? Every 2xx that answered, or declined, does:
/// the call was made, whatever its usage says. A 2xx that is a refusal in
/// its own words does only when its body says it was billed — a token
/// counted or a charge above zero.
pub fn books(reply: &Value, refused: bool) -> bool {
    if !refused {
        return true;
    }
    let usage = reply.get("usage").filter(|u| !u.is_null());
    normalize_usage(usage).is_some()
        || usage
            .and_then(|u| u.get("cost"))
            .and_then(Value::as_f64)
            .is_some_and(|c| c.is_finite() && c > 0.0)
        || gateway_charge(reply).is_some_and(|c| c > 0.0)
}

/// THE CHARGE VERCEL AI GATEWAY PUTS ON A REPLY — its OpenAI Decisions docs
/// show the request's cost in USD as a string under
/// `provider_metadata.gateway.cost`, where OpenRouter puts `usage.cost`.
fn gateway_charge(reply: &Value) -> Option<f64> {
    let n = match reply.pointer("/provider_metadata/gateway/cost")? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }?;
    (n.is_finite() && n >= 0.0).then_some(n)
}

/// THE ROW ONE REQUEST BOOKS — pure. From the target, the site that asked,
/// the reply's own usage block and self-description, and the request's time;
/// nothing else is read, so nothing else can reach the ledger. `said` is what
/// the request carried, which no reply field booked may repeat.
pub fn row(
    t: &Target,
    site: Option<&str>,
    reply: &Value,
    requested_model: Option<&str>,
    latency_ms: u64,
    said: &Said,
) -> DecisionUsage {
    let spend = reported_spend(&t.preset, reply);
    let never = Never {
        key: t.key.as_deref(),
        said,
    };
    let named = || {
        id_like(
            reply.get("model").and_then(Value::as_str),
            false,
            ID_MAX,
            &never,
        )
    };
    let requested = || requested_model.map(str::to_string);
    // A Language-models endpoint's call books the id it sent, as the relay
    // books its chat calls — the id every price of that endpoint is keyed by.
    let model = if t.host != BUILTIN_HOST {
        named().or_else(requested)
    } else {
        requested().or_else(named)
    };
    DecisionUsage {
        caller: format!("{DECISION_PREFIX}{}", site.unwrap_or(UNATTRIBUTED)),
        endpoint: t.books_as.clone(),
        class: t.class,
        provider: t.preset.clone(),
        model,
        counts: normalize_usage(reply.get("usage").filter(|u| !u.is_null())).unwrap_or_default(),
        cost_usd: spend.cost_usd.or_else(|| gateway_charge(reply)),
        variant: id_like(spend.variant.as_deref(), true, VARIANT_MAX, &never),
        generation_id: id_like(spend.generation_id.as_deref(), false, ID_MAX, &never),
        latency_ms,
    }
}

/// Book a row, detached: a decision never waits on the ledger, and a failed
/// write is logged, never a failed decision.
pub fn book(pg: &PgPool, row: DecisionUsage) {
    let pg = pg.clone();
    tokio::spawn(async move {
        if let Err(e) = record_decision_usage(&pg, &row).await {
            tracing::warn!(
                "[decide] a decision call was not booked ({}): {e}",
                row.caller
            );
        }
    });
}

// ── How the cost page names a row ────────────────────────────────────────────

/// A booked site's name: the census's label, "Test" for an admin's Test, and
/// the id itself for anything else.
pub fn feature_label(feature: &str) -> String {
    match feature {
        TEST => "Test".into(),
        UNATTRIBUTED => "Unattributed".into(),
        id => def_of(id).map_or_else(|| id.to_string(), |d| d.label.to_string()),
    }
}

/// A booked host's name, from the registry as it is now: an added host's
/// label, the built-in host's preset label, or None for a host since removed
/// (the page then names it by its id).
pub fn host_label(s: &DecideState, host: &str) -> Option<String> {
    if host == BUILTIN_HOST {
        return meta_of(BUILTIN_HOST).map(|m| m.label.to_string());
    }
    s.hosts
        .get(host)
        .map(|h| h.label.trim())
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .or_else(|| {
            s.hosts
                .get(host)
                .and_then(|h| meta_of(&h.preset))
                .map(|m| m.label.to_string())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::fixture;
    use serde_json::json;

    fn target(preset: &str, books_as: &str, class: &'static str) -> Target {
        Target {
            // As hosts.rs builds them: the built-in host is one host whatever
            // endpoint it runs on; an added host is its id.
            host: if preset == BUILTIN_HOST {
                BUILTIN_HOST.into()
            } else {
                books_as.trim_start_matches(DECISION_PREFIX).into()
            },
            preset: preset.into(),
            label: "Host".into(),
            wire: crate::config::WIRE_SYSTEMONE,
            url: "https://openrouter.ai/api/alpha/decisions".into(),
            key: Some(KEY.into()),
            model: Some("typesafe/jev-1.13".into()),
            timeout_ms: 4_000,
            ceiling: 20,
            endpoint: None,
            provider_prefs: None,
            books_as: books_as.into(),
            class,
        }
    }

    const KEY: &str = "sk-or-v1-not-a-real-key-0123456789abcdef";
    const STATE_TEXT: &str = "I was charged twice and my card is over its limit";

    #[test]
    fn an_openrouter_decision_books_its_own_usage_charge_and_model_under_the_site() {
        // OpenRouter's documented reply: three answers from ONE request, its
        // usage and its charge (`usage.cost`, what OpenRouter bills).
        let reply = fixture("tests/fixtures/answers/openrouter-decisions-200.json");
        let t = target("openrouter", "decide:openrouter", "cloud");
        let r = row(
            &t,
            Some("ticket-relevance"),
            &reply,
            t.model.as_deref(),
            812,
            &Said::default(),
        );
        assert_eq!(r.caller, "decide:ticket-relevance");
        assert_eq!(r.endpoint, "decide:openrouter");
        assert_eq!((r.class, r.provider.as_str()), ("cloud", "openrouter"));
        // The model that answered, not the alias asked for.
        assert_eq!(r.model.as_deref(), Some("typesafe/jev-1.13-20260917"));
        // THE ONE REQUEST'S USAGE, once: three answers rode it, and the row
        // is the request, so nothing is multiplied by them.
        assert_eq!(
            (r.counts.prompt_tokens, r.counts.completion_tokens),
            (476, 70)
        );
        assert_eq!(r.cost_usd, Some(1.9992e-05));
        assert_eq!(r.variant.as_deref(), Some("TypeSafe"));
        assert_eq!(
            r.generation_id.as_deref(),
            Some("gen-dec-1789738314-X5e5eKGQdvR9rblyX250")
        );
        assert_eq!(r.latency_ms, 812);
    }

    /// The ask a site sends, as the wire seals it before it is sent.
    fn sent() -> Said {
        Said::of(&crate::wire::sealed(
            &crate::Ask::new(json!({"message": STATE_TEXT, "customer": "Zyxwvut"})).q(
                "q",
                crate::Question::noul("Does the message ask for money back?"),
            ),
        ))
    }

    #[test]
    fn a_row_holds_no_state_no_question_and_no_key() {
        // A reply that echoes everything a careless proxy could: the state,
        // the question and the bearer, in every field a row reads — the
        // serving provider (spaces allowed) the whole message.
        let reply = json!({
            "model": format!("{STATE_TEXT} Does the message ask for money back?"),
            "provider": STATE_TEXT,
            "id": "Zyxwvut",
            "answers": {"q": {"type": "noul", "noul": 0.9}},
            "usage": {"input_tokens": 12, "output_tokens": 1}
        });
        // `openrouter` so the reply's `id` is read as its generation id.
        let t = target("openrouter", "decide:proxy", "cloud");
        let r = row(
            &t,
            Some("ticket-relevance"),
            &reply,
            Some("jev-latest"),
            5,
            &sent(),
        );
        let booked = format!("{r:?}");
        for never in [STATE_TEXT, "money back", "Zyxwvut", KEY] {
            assert!(
                !booked.contains(never),
                "{never:?} reached the row: {booked}"
            );
        }
        // The echoed model is not an id, so the one asked for is booked.
        assert_eq!(r.model.as_deref(), Some("jev-latest"));
        assert_eq!((r.variant, r.generation_id), (None, None));
        // The usage is still the reply's.
        assert_eq!(
            (r.counts.prompt_tokens, r.counts.completion_tokens),
            (12, 1)
        );
    }

    #[test]
    fn an_echo_cut_short_or_holding_the_bearer_is_not_booked_either() {
        let t = target("openrouter", "decide:proxy", "cloud");
        let bearer = format!("Bearer {KEY}");
        let upper_key = KEY.to_ascii_uppercase();
        for provider in [
            // The start of the message, cut where a short field would be.
            "I was charged twice and my card",
            // A short state value, inside a longer name.
            "Zyxwvut AI",
            // The bearer the request carried.
            bearer.as_str(),
            // Any of it in other letters is still the request's.
            "I WAS CHARGED TWICE AND MY CARD",
            "zyxwvut ai",
            upper_key.as_str(),
        ] {
            let reply = json!({"model": "jev-1", "provider": provider, "usage": {}});
            let r = row(&t, None, &reply, None, 5, &sent());
            assert_eq!(r.variant, None, "{provider:?}");
        }
        // A serving provider's name longer than any provider's is not one.
        let long = "Inference ".repeat(7);
        let reply = json!({"model": "jev-1", "provider": long, "usage": {}});
        assert_eq!(row(&t, None, &reply, None, 5, &sent()).variant, None);
    }

    #[test]
    fn an_id_the_request_merely_shares_letters_with_is_still_booked() {
        // Word boundaries: the state's "open" is not the "open" inside
        // "openai", and no string of the request holds "openai/charged-v2"
        // as a word, though "charged" is in the message. Strings shorter
        // than four characters are never compared at all.
        let said = Said::of(
            &crate::Ask::new(json!({"status": "open", "message": STATE_TEXT}))
                .q("q", crate::Question::noul("Does it?")),
        );
        let t = target("openrouter", "decide:openrouter", "cloud");
        let reply = json!({"model": "openai/charged-v2", "provider": "OpenAI",
            "id": "gen-dec-1", "usage": {}});
        let r = row(&t, None, &reply, Some("asked"), 5, &said);
        assert_eq!(r.model.as_deref(), Some("openai/charged-v2"));
        assert_eq!(r.variant.as_deref(), Some("OpenAI"));
        assert_eq!(r.generation_id.as_deref(), Some("gen-dec-1"));
        assert!(holds("a b", "a b") && !holds("ab c", "b c") && holds("x-open", "open"));
    }

    #[test]
    fn a_self_hosted_host_books_as_local_and_a_reply_with_no_usage_books_zero_not_a_guess() {
        // A classifier's /predict reports nothing: the call is booked (it
        // happened) with no tokens and no charge, and its class is local, so
        // the ledger prices it at $0.
        let reply = json!([{"label": "entailment", "score": 0.9}]);
        let t = target("tei", "decide:tei", "local");
        let r = row(
            &t,
            Some("workflow-match"),
            &reply,
            None,
            30,
            &Said::default(),
        );
        assert_eq!(r.class, "local");
        assert_eq!(r.counts, talaria_gateway::usage::TokenCounts::default());
        assert_eq!(r.cost_usd, None);
        assert_eq!(r.model, None);
    }

    #[test]
    fn a_pick_on_your_language_models_books_under_that_endpoint_and_the_id_it_sent() {
        // The built-in host's request IS that endpoint's chat call: its
        // name is the row's endpoint, so its published price, an admin's
        // price of it, and its class apply as to any of its chat calls.
        // OpenAI-style endpoints answer a request for `gpt-4o` naming the
        // dated snapshot that served it; the relay books the id it SENT —
        // what "included in a plan", a manual rate and an exact published
        // price are keyed by — and so does this.
        let reply = json!({"id": "chatcmpl-1", "model": "gpt-4o-2024-08-06",
            "choices": [], "usage": {"prompt_tokens": 60, "completion_tokens": 1}});
        let t = target(BUILTIN_HOST, "openai", "cloud");
        let r = row(&t, None, &reply, Some("gpt-4o"), 90, &Said::default());
        assert_eq!(r.endpoint, "openai");
        assert_eq!(r.provider, BUILTIN_HOST);
        assert_eq!(
            r.model.as_deref(),
            Some("gpt-4o"),
            "the id sent, not the dated one"
        );
        assert_eq!(
            talaria_gateway::usage::decision_host_of(&r.endpoint).0,
            BUILTIN_HOST,
            "the cost page reads it back as the built-in host's"
        );
        // An ask that named no site is booked so the page shows it.
        assert_eq!(r.caller, "decide:unattributed");
        // Even an endpoint named like a decision host's ledger text — one
        // made before the fleet refused such names — is the built-in host's.
        let t = target(BUILTIN_HOST, "decide:lab", "cloud");
        let r = row(&t, None, &reply, Some("gpt-4o"), 90, &Said::default());
        assert_eq!(r.model.as_deref(), Some("gpt-4o"));
        // An added host's row names the model that answered instead: an
        // alias asked for is a question, and only its own charge prices it.
        let added = target("openai", "decide:openai", "cloud");
        let r = row(&added, None, &reply, Some("gpt-4o"), 90, &Said::default());
        assert_eq!(r.model.as_deref(), Some("gpt-4o-2024-08-06"));
    }

    #[test]
    fn a_refusal_books_only_what_its_body_says_was_billed() {
        // Requesty's captured refusal is an ANSWER (a model declining), with
        // its usage: booked.
        let declined = fixture("tests/fixtures/answers/requesty-refusal-200.json");
        assert!(books(&declined, false));
        // OpenRouter's captured 200-with-an-error carries no usage: nothing.
        let error = fixture("tests/fixtures/answers/openrouter-200-error.json");
        assert!(!books(&error, true));
        // The same error with a usage block, or a charge, is billed.
        assert!(books(
            &json!({"error": {"code": 502}, "usage": {"input_tokens": 9, "output_tokens": 0}}),
            true
        ));
        assert!(books(
            &json!({"error": {"code": 502}, "usage": {"cost": 0.0001}}),
            true
        ));
        assert!(!books(
            &json!({"error": {"code": 502}, "usage": {"cost": 0}}),
            true
        ));
    }

    #[test]
    fn a_vercel_decision_books_the_charge_its_gateway_reports() {
        // Vercel's documented reply: usage in the Decisions shape, and the
        // request's charge as a USD string under provider_metadata.gateway.
        let reply = fixture("tests/fixtures/answers/vercel-decisions-200.json");
        let t = target("vercel", "decide:vercel", "cloud");
        let r = row(
            &t,
            Some("ticket-relevance"),
            &reply,
            None,
            90,
            &Said::default(),
        );
        assert_eq!(r.cost_usd, Some(0.0000096));
        assert_eq!(
            (r.counts.prompt_tokens, r.counts.completion_tokens),
            (96, 0)
        );
        assert_eq!(r.model.as_deref(), Some("openai/gpt-6-luna-decisions"));
        // OpenAI's documented reply names no charge: nothing is made up.
        let openai = fixture("tests/fixtures/answers/openai-decisions-200.json");
        let t = target("openai", "decide:openai", "cloud");
        assert_eq!(
            row(&t, None, &openai, None, 90, &Said::default()).cost_usd,
            None
        );
        // A refusal that carries a charge was billed; a charge that is not a
        // number is no charge.
        assert!(books(
            &json!({"error": {}, "provider_metadata": {"gateway": {"cost": "0.0001"}}}),
            true
        ));
        assert!(!books(
            &json!({"error": {}, "provider_metadata": {"gateway": {"cost": "n/a"}}}),
            true
        ));
        let odd = json!({"provider_metadata": {"gateway": {"cost": "-1"}}});
        assert_eq!(
            row(&t, None, &odd, None, 1, &Said::default()).cost_usd,
            None
        );
    }

    #[test]
    fn the_test_and_every_site_have_a_name_on_the_cost_page() {
        assert_eq!(feature_label(TEST), "Test");
        assert_eq!(feature_label("ticket-relevance"), "Ticket-thread gate");
        assert_eq!(feature_label("someday-site"), "someday-site");
        // No site may take the Test's or the unattributed id.
        for s in crate::DECIDE_SITES {
            assert!(s.id != TEST && s.id != UNATTRIBUTED, "{}", s.id);
            assert_eq!(feature_label(s.id), s.label);
        }
        // Every site this crate asks for books under a census id, so the
        // cost page names it.
        for site in [
            crate::action::SITE,
            crate::enough::SITE,
            crate::focus::SITE,
            crate::guard::SITE,
            crate::scope::SITE,
            crate::speech::SITE,
        ] {
            assert!(def_of(site).is_some(), "{site} is not in the census");
        }
    }

    #[test]
    fn a_host_is_named_as_it_is_now_and_a_removed_one_by_nothing() {
        let mut s = DecideState::default();
        s.hosts.insert(
            "openrouter".into(),
            crate::config::Host {
                preset: "openrouter".into(),
                label: "OpenRouter (team)".into(),
                ..Default::default()
            },
        );
        assert_eq!(
            host_label(&s, "openrouter").as_deref(),
            Some("OpenRouter (team)")
        );
        assert_eq!(
            host_label(&s, BUILTIN_HOST).as_deref(),
            meta_of(BUILTIN_HOST).map(|m| m.label)
        );
        assert_eq!(host_label(&s, "gone"), None);
    }
}
