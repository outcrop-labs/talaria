// RESEARCH, AS A DURABLE RUN — a pipeline that must not die with its process.
//
// WHY A RUN AT ALL. An in-process pipeline answers "the app restarted while
// I was researching" with `set status = 'error', error = 'run went stale'`
// forty-five minutes after the fact, to a person who had asked a question and
// waited. Nothing was lost when that process died — every search that had come
// back was in memory and would have been in the report — but nothing had ever
// been WRITTEN DOWN in a form another process could pick up.
//
// This file is that cursor. The run is a sequence of small steps over a
// checkpoint that carries the resume position AND the work so far — the round,
// how many of the round's queries have come back, every finding, and the whole
// citation registry — so a driver on any instance can re-enter the loop at the
// exact query that had not run yet. `runs/reclaim.rs` is what re-enters it.
//
// ── THE STEPS, and why they are this small ──────────────────────────────────
//
//   begin       write the domain row if it is missing, resolve the search model
//               and the depth budget. NO billed call.
//   plan        ONE persona call: this round's queries (recon skips it — its
//               single query is the question).
//   search      ONE sonar call: one query, its findings, its sources. At a
//               round boundary with rounds still to spend it also asks — one
//               cheap typed judgment — whether what it has already answers
//               the ask, and goes straight to the report if it does.
//   synthesize  ONE persona call: the report.
//   artifact    create the report artifact and LINK it to the run, so a
//               re-entry can find the one it already made.
//   save        write the body, the members' editor grants, the citation rows
//               and the domain record's terminal fields. Every one idempotent.
//   publish     index the report, notify the owner, done.
//
// ONE BILLED CALL PER STEP, CHECKPOINTED IMMEDIATELY AFTER, is the whole reason
// the steps are cut here and not somewhere more convenient. The runtime is
// AT-LEAST-ONCE (runs/define.rs states the seven ways), and research is the
// place where a lost checkpoint is expensive rather than theoretical: a search
// stage that ran and did not checkpoint is PAID FOR A SECOND TIME on resume.
//
// WHAT A RE-ENTRY REPEATS, IN THE WORST CASE, per step: begin nothing (`on
// conflict do nothing`); plan one planner call, re-planned rather than
// duplicated; search ONE sonar call, re-billed, for the one query in flight,
// plus the round-boundary judgment above when the step that died had got that
// far;
// synthesize one synthesis call, re-billed, nothing downstream yet; artifact a
// SECOND artifact only if the process dies between the create and the link,
// which is one statement apart (the loser is an empty untitled doc); save
// nothing that is not keyed (saveArtifact overwrites the same id, citation rows
// are `on conflict do nothing`); publish the index is content-hashed so a
// repeat is a no-op — the NOTIFICATION is the one repeat this file cannot close
// from here, which is why `publish` is the last step and does nothing after it.
//
// THE OTHER HAZARDS, answered: abandoned-but-running — every step calls
// `stop_if_abandoned` before each outward call (risk 2); the run never messages
// anybody to ask anything — the no-sources park was removed 2026-08-28 (ticket
// #5: two runs sat 'awaiting' for hours reading as working ones), it retries by
// itself and then fails with a sentence in `error` (risk 3, and 4/5 are moot
// with nobody asked); `start_research` passes the research record's own uuid as
// the run id, so one research row can only ever have one run (risk 6); the tail
// is publish's (risk 7).
//
// TESTABILITY IS A DESIGN CONSTRAINT: every edge — the models, the artifacts,
// the domain rows, the index, the bell — is a field on `ResearchRunDeps`, so
// the tests below drive whole runs with no database, no Redis and no gateway.
//
// CANCELLATION IS STEP-BOUNDARY ONLY. `run_harness` takes no abort signal, so
// cancellation here is `stop_if_abandoned` before each outward call, plus the
// driver's abandon-by-rejection. An in-flight call is bounded by the gateway's
// own ten-minute timeout instead. The abandoned copy still stops SPENDING at
// the next boundary; what it cannot do is tear down a request already on the
// wire.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use futures_util::future::BoxFuture;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;

use talaria_artifacts::{
    SaveArtifactPatch, agent_category_folder, attach_artifact, create_artifact, save_artifact,
};
use talaria_capability_reach::{ReachVia, Supplier, reach_for_keys};
use talaria_fleet_layout::describe_agent;
use talaria_harness::run::{
    RunContext, RunLedger, capability_keys_for, real_deps as harness_real_deps, run_harness,
};
use talaria_harness::transport::LedgerSource;
use talaria_harness_defs::defs::research::{
    ResearchDepth, ScopeInput, ScopeVerdict, SearchSink, SynthSource, SynthesisInput,
    ToolSearchDeps, clamp_queries, queries_from_lines, queries_harness, scope_harness,
    search_harness, search_transport, synthesis_harness, tool_search_transport,
};
use talaria_kb::perms::{EditorGrant, set_editors};
use talaria_model_access::gateway_models;
use talaria_model_roles::resolve_role_model;
use talaria_notify::{
    NotificationInput, NotifyDeps, NotifyEntity, NotifyMeta, add_notification_with, entity,
};
use talaria_retrieval::index::IndexDoc;
use talaria_retrieval::sources::{index_activity, index_personal};
use talaria_retrieval::{embed, qdrant};
use talaria_runs_define::{
    DEFAULT_MAX_ATTEMPTS, DecisionOption, DecisionRequest, RunDefinition, RunStepContext,
    StepResult, audience, register_run,
};
use talaria_source_registry::{ResearchSource, SourceRegistry, SourceSeed};
use talaria_state::AppState;

pub const ORG_AGENT_RUN: &str = "research_runs.requested_by = research_runs.agent_model \
     and exists(select 1 from agent_defs d \
                where d.model = research_runs.agent_model and d.owner_user_id is null)";
/// The same test, one run at a time, for the run driver's report edges — the
/// list and role queries inline the fragment; the driver's deps closure holds
/// this. A missing row answers false, which reads as "personal": a run whose
/// record is gone writes no more reports anyway.
pub async fn is_org_agent_run(pg: &PgPool, run_id: &str) -> Result<bool, sqlx::Error> {
    // AssertSqlSafe: the interpolation is ORG_AGENT_RUN, this module's own
    // predicate — no caller text reaches the statement.
    let sql = format!("select ({ORG_AGENT_RUN}) from research_runs where id = $1::uuid");
    let row: Option<(bool,)> = sqlx::query_as(sqlx::AssertSqlSafe(sql.as_str()))
        .bind(run_id)
        .fetch_optional(pg)
        .await?;
    Ok(row.map(|(v,)| v).unwrap_or(false))
}
/// The run's discussion, if it has one. Reads the column `ensure_research_
/// conversation` owns: ownerless org runs and rows predating the eager
/// conversation answer None, which is the run definition's signal to proceed
/// without asking anything of a discussion that does not exist.
pub async fn conversation_of_run(pg: &PgPool, run_id: &str) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("select conversation_id::text from research_runs where id = $1::uuid")
            .bind(run_id)
            .fetch_optional(pg)
            .await?;
    Ok(row.and_then(|(v,)| v))
}

/// The registry key and the `kind` column. Written into every row this
/// definition has ever produced, so it never changes.
pub const RESEARCH_RUN_KIND: &str = "research";

// ── The depth budgets ────────────────────────────────────────────────────────
//
// Declared here rather than in the domain module: this module is loaded so the
// reclaim sweep can drive a research run it finds, and an import back into the
// domain module would be a cycle. The domain module re-exports the public names
// (`research_modes`, `plan_search`, …) so no caller moves.

/// The mode's spelling as the harness inputs and the role suffix carry it.
pub fn depth_str(mode: ResearchDepth) -> &'static str {
    match mode {
        ResearchDepth::Recon => "recon",
        ResearchDepth::Brief => "brief",
        ResearchDepth::Expedition => "expedition",
    }
}

/// Depth budget + search model preference per mode. Query counts bound each
/// round; rounds bound the expedition loop. Overridable for tests via env.
#[derive(Debug, Clone)]
pub struct ModeBudget {
    pub rounds: u64,
    pub queries: u64,
    pub search: Vec<&'static str>,
    pub blurb: &'static str,
}

fn base_budget(mode: ResearchDepth) -> ModeBudget {
    match mode {
        ResearchDepth::Recon => ModeBudget {
            rounds: 1,
            queries: 1,
            search: vec!["sonar", "sonar-pro"],
            blurb: "one fast pass: a cited answer in minutes",
        },
        ResearchDepth::Brief => ModeBudget {
            rounds: 1,
            queries: 3,
            search: vec!["sonar-pro", "sonar"],
            blurb: "planned angles, one synthesis: a briefing",
        },
        ResearchDepth::Expedition => ModeBudget {
            rounds: 3,
            queries: 4,
            search: vec!["sonar-pro", "sonar-reasoning-pro", "sonar"],
            blurb: "iterative deep dive: a full report",
        },
    }
}

/// Unset, unparsable or zero `TALARIA_RESEARCH_MAX_ROUNDS` all answer None; a
/// positive integer is the operator's own round bound.
fn env_rounds() -> Option<u64> {
    std::env::var("TALARIA_RESEARCH_MAX_ROUNDS")
        .ok()?
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0)
}

/// The picker's mode list: what the UI shows next to each button.
pub fn research_modes() -> Vec<(&'static str, &'static str)> {
    [
        ResearchDepth::Recon,
        ResearchDepth::Brief,
        ResearchDepth::Expedition,
    ]
    .into_iter()
    .map(|m| (depth_str(m), base_budget(m).blurb))
    .collect()
}

// ── The dials ────────────────────────────────────────────────────────────────
//
// WHY THREE NUMBERS BESIDE THE MODE. A mode is a name for a shape of run, and
// a name is all it is: somebody who wanted an expedition's rounds over a
// brief's handful of angles had to take the whole preset or none of it. The
// dials are that preset taken apart — how long to work, how wide to cast, how
// many citations the report may stand on — so a caller moves one axis and
// leaves the others where the mode put them. A mode nobody has dialled is
// EXACTLY its preset: recon, brief and expedition read through the maps
// below to the same rounds and angles `base_budget` always gave them (1×1,
// 1×3, 3×4), so turning the dials on changes nobody's bill until somebody
// turns one. `base_budget` keeps its own numbers for the picker's blurbs,
// and the maps are pinned to it by test.
/// How hard a run works, on the three axes that trade off against each other.
/// Each is 1..=3; `validate` is the gate, and the route answers 400 with the
/// field it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dials {
    /// How many rounds the loop may spend.
    pub effort: u8,
    /// How many angles each round plans.
    pub breadth: u8,
    /// How many sources the report may stand on.
    pub sources: u8,
}

impl Dials {
    /// The mode's own preset — and the meaning of an input that names no
    /// dials at all.
    pub fn from_mode(mode: ResearchDepth) -> Dials {
        match mode {
            ResearchDepth::Recon => Dials {
                effort: 1,
                breadth: 1,
                sources: 1,
            },
            ResearchDepth::Brief => Dials {
                effort: 1,
                breadth: 2,
                sources: 2,
            },
            ResearchDepth::Expedition => Dials {
                effort: 3,
                breadth: 3,
                sources: 3,
            },
        }
    }

    /// In band on every axis, or the FIELD NAME of the first one that is not:
    /// a number nobody can locate is not an error message.
    pub fn validate(self) -> Result<Dials, String> {
        for (field, v) in [
            ("effort", self.effort),
            ("breadth", self.breadth),
            ("sources", self.sources),
        ] {
            if !(1..=3).contains(&v) {
                return Err(format!("{field} must be 1, 2 or 3 (got {v})"));
            }
        }
        Ok(self)
    }

    /// Rounds of the loop. The three maps are deliberately not linear — the
    /// top of a dial is a person saying they want the deep version, and
    /// doubling is what makes that choice visible in the work. Written
    /// saturating rather than exhaustive so a dial that got past `validate`
    /// reads as the end of its band instead of deciding a paid run's budget
    /// by panic.
    pub fn rounds(self) -> u64 {
        match self.effort {
            0 | 1 => 1,
            2 => 2,
            _ => 3,
        }
    }

    /// Angles per round — the planner's `max`.
    pub fn queries(self) -> u64 {
        match self.breadth {
            0 | 1 => 1,
            2 => 3,
            _ => 4,
        }
    }

    /// The ceiling on citations the report may stand on.
    pub fn max_sources(self) -> u64 {
        match self.sources {
            0 | 1 => 6,
            2 => 12,
            _ => 24,
        }
    }
}

/// The budget a run with these dials gets: the mode keeps its search-model
/// preference and its blurb, the dials say how much work to do. The env
/// override still outranks the effort dial, because
/// `TALARIA_RESEARCH_MAX_ROUNDS` exists to keep a run on somebody's laptop
/// short and a dial that could lengthen it again would defeat that.
pub fn budget_for_dials(mode: ResearchDepth, dials: Dials) -> ModeBudget {
    ModeBudget {
        rounds: env_rounds().unwrap_or_else(|| dials.rounds()),
        queries: dials.queries(),
        ..base_budget(mode)
    }
}

// ── Search planning ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchVia {
    Native,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPlan {
    pub model: String,
    pub via: SearchVia,
    pub supplier: Option<Supplier>,
}

/// THE REASON A RUN CANNOT START, phrased for the person who can fix it.
/// Exported so the route and the MCP tool report the same sentence.
pub const NO_SEARCH_REASON: &str = "this workspace cannot search yet. Either connect a search backend (Settings \u{2192} Search, e.g. a self-hosted SearXNG) so any model can research through it, or register a model with native web search and assign it to the research role";

pub type ModelsFn = Arc<dyn Fn() -> BoxFuture<'static, Vec<String>> + Send + Sync>;
pub type RoleModelFn = Arc<dyn Fn(String) -> BoxFuture<'static, Option<String>> + Send + Sync>;
pub type PathOfFn = Arc<dyn Fn(String) -> BoxFuture<'static, Option<SearchPlan>> + Send + Sync>;

/// The planner's three reads, injectable so the CHOICE RULE is tested without
/// a database.
pub struct PlanSearchDeps {
    pub models: ModelsFn,
    pub role_model: RoleModelFn,
    pub reach: PathOfFn,
}

/// HOW THE RUN'S SEARCH MODEL IS CHOSEN — proof required, in this order:
///
/// 1. The admin said which one (`research-<mode>` role), but only when the
///    capability is PROVEN, never presumed — the founder's rule, after a run
///    asked a plain chat model to search the live web and got a fluent brief
///    from training data. Silence is not a capability HERE, where the model is
///    chosen: `reach_for_keys` says `native` only when a probe or catalog
///    MEASURED this model browsing, and says `tool` when a search backend is
///    really there on this install.
/// 2. A model that searches on its own, if the org has one — asked of its
///    CAPABILITY FACTS, so a new sonar spelling is picked up the day it is
///    registered.
/// 3. Anything routable, through our own search (the model only has to be able
///    to call a tool, which is most of them).
pub async fn plan_search_with(mode: ResearchDepth, deps: &PlanSearchDeps) -> Option<SearchPlan> {
    let assigned = (deps.role_model)(format!("research-{}", depth_str(mode))).await;
    if let Some(assigned) = assigned
        && let Some(plan) = (deps.reach)(assigned).await
    {
        return Some(plan);
    }

    let models = (deps.models)().await;
    if models.is_empty() {
        return None;
    }
    let plans: Vec<Option<SearchPlan>> =
        futures_util::future::join_all(models.into_iter().map(|m| (deps.reach)(m))).await;
    let flat: Vec<SearchPlan> = plans.into_iter().flatten().collect();
    flat.iter()
        .find(|p| p.via == SearchVia::Native)
        .cloned()
        .or_else(|| flat.first().cloned())
}

/// The real planner over the pool.
pub async fn plan_search(pg: &PgPool, mode: ResearchDepth) -> Option<SearchPlan> {
    plan_search_with(mode, &real_plan_search_deps(pg)).await
}

fn real_plan_search_deps(pg: &PgPool) -> PlanSearchDeps {
    let pg_models = pg.clone();
    let pg_role = pg.clone();
    let pg_reach = pg.clone();
    PlanSearchDeps {
        models: Arc::new(move || {
            let pg = pg_models.clone();
            Box::pin(async move {
                // A read failure means "no models",
                // and the planner returns None rather than starting a blind run.
                gateway_models(&pg)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|m| m.id)
                    .collect()
            })
        }),
        role_model: Arc::new(move |role: String| {
            let pg = pg_role.clone();
            Box::pin(async move { resolve_role_model(&pg, &role).await.ok().flatten() })
        }),
        reach: Arc::new(move |model: String| {
            let pg = pg_reach.clone();
            Box::pin(async move {
                let keys = capability_keys_for(&pg, &model).await;
                let reach = reach_for_keys(&pg, &keys, &["search"]).await;
                match reach.get("search").and_then(|r| r.via) {
                    Some(ReachVia::Tool) => Some(SearchPlan {
                        model,
                        via: SearchVia::Tool,
                        supplier: reach.get("search").and_then(|r| r.supplier.clone()),
                    }),
                    Some(ReachVia::Native) => Some(SearchPlan {
                        model,
                        via: SearchVia::Native,
                        supplier: None,
                    }),
                    None => None,
                }
            })
        }),
    }
}

/// A deep-research-class search model is an agentic researcher in itself (each
/// call runs its own multi-search sweep) — shrink OUR loop so effort doesn't
/// multiply: fewer, bigger stages instead of many small ones.
///
/// AUDIT NOTE, left as-is deliberately: this is capability reasoning done by
/// REGEX ON A MODEL NAME (`/deep-research/i`) rather than a declared
/// capability. Not converted because "runs its
/// own multi-search sweep" is a genuinely new capability; the right end state
/// is a `deep-research` capability a probe or catalog declares. Until then the
/// substring match is honest about being a heuristic.
fn is_deep_research_model(model: &str) -> bool {
    model.to_lowercase().contains("deep-research")
}

pub fn adapt_budget(budget: ModeBudget, search_model: &str) -> ModeBudget {
    if !is_deep_research_model(search_model) {
        return budget;
    }
    ModeBudget {
        rounds: budget.rounds.min(2),
        queries: 1,
        ..budget
    }
}

// ── Input and checkpoint ─────────────────────────────────────────────────────

/// Everything the pipeline needs that does not change while it runs. On the
/// RUN's input rather than read back from `research_runs` every step because
/// the run row is written first: a process that dies between the two inserts
/// leaves a run that can still rebuild the domain record from what it was
/// started with. camelCase serde — the keys were camelCase from the first row
/// written, and an input a previous deploy wrote must re-enter here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchInput {
    pub question: String,
    pub mode: ResearchDepth,
    pub agent_model: String,
    pub owner_user_id: Option<String>,
    pub requested_by: String,
    /// THE RUN THIS ONE EXTENDS, for a follow-up asked from a report's own
    /// conversation. On the INPUT because a resumed run must seed the same
    /// registry the first attempt did — the parent's sources go into the
    /// checkpoint at `begin`, so [1]..[n] keep meaning what the
    /// already-written prose says they mean however many times the driver
    /// dies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_run_id: Option<String>,
    /// HOW HARD THIS RUN WORKS, when the caller said. None means the mode's
    /// own preset (`Dials::from_mode`) and is what every input written before
    /// the dials existed deserializes to — so a run reclaimed across the
    /// deploy that added them keeps the budget it was started with.
    #[serde(default)]
    pub dials: Option<Dials>,
    /// THE THREAD THIS RUN REPORTS INTO, when the caller named one instead of
    /// letting the run make its own. On the INPUT for the same reason as the
    /// parent link: `start_research` writes it into the row, and a reclaim
    /// that had to rebuild the domain record from this input must put the run
    /// back in the conversation people are reading rather than open a second
    /// one beside it. Access was proved by the route that took it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
}

/// What the NEXT step does — the one field the driver's re-entry branches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResearchStage {
    Scope,
    Plan,
    Search,
    Synthesize,
    Artifact,
    Save,
    Publish,
}

/// THE RESUME CURSOR, and the work so far. It carries findings and sources
/// rather than only positions because the alternative is re-running completed
/// searches to rebuild them — every one of those is a paid model call.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchCheckpoint {
    pub stage: ResearchStage,
    /// Resolved once, in `begin`, and then fixed for the life of the run: an
    /// admin re-pointing the `research-*` role mid-expedition must not switch
    /// models between one round and the next.
    pub search_model: String,
    /// HOW that model reaches the web, resolved in the same breath: the plan's
    /// supplier when the model is blind and a tool does the searching, null
    /// when it searches as part of answering.
    pub search_supplier: Option<Supplier>,
    /// The adapted depth budget, likewise resolved once.
    pub rounds: u64,
    pub per_round: u64,
    /// The ceiling on the citations the REPORT may stand on, from the
    /// `sources` dial. ZERO IS NO CAP, and zero is what a checkpoint written
    /// before the dials existed deserializes to: a run already in flight
    /// finishes on the budget it started with rather than refusing to resume.
    #[serde(default)]
    pub max_sources: u64,
    /// How many of `sources` a follow-up inherited from its parent's report.
    /// The cap counts the run's OWN finds: the inherited ones are the
    /// numbers the parent's prose already cites, lowest in the registry, and
    /// a cap that counted them would keep the parent's sources and drop
    /// every one this run went out and read. Zero on a fresh run and on any
    /// checkpoint written before this field existed.
    #[serde(default)]
    pub seeded_sources: u64,
    /// 1-based. `round > rounds` means the loop is done.
    pub round: u64,
    /// This round's planned queries, in order.
    pub plan: Vec<String>,
    /// How many of `plan` have COME BACK and are already in `findings`. The
    /// single number that makes "resume mid-round" mean anything.
    pub done: u64,
    /// Across all rounds — the `queries` stat, and the number in the phase
    /// line.
    pub queries_run: u64,
    /// One markdown note per query that has run, in order.
    pub findings: Vec<String>,
    pub sources: Vec<ResearchSource>,
    /// Any query threw. Goes to the synthesis harness, which grounds against
    /// it.
    pub search_failed: bool,
    /// How many times the run has re-searched on its own after a round that
    /// found nothing citable — nobody is asked any more; this bounds the run's
    /// OWN retries.
    #[serde(default)]
    pub retries: u64,
    /// How many times the CURRENT query hit `SEARCH_CALL_BUDGET` and was
    /// re-entered from this checkpoint. Reset with each query that lands;
    /// at `MAX_SEARCH_TIMEOUTS` the query is recorded as a failed search
    /// (one dead query costs one angle) instead of being asked again.
    #[serde(default)]
    pub search_timeouts: u64,
    /// What the scope step said the ask IS — the read that was posted to the
    /// discussion on the crisp path, kept so every planning round works against
    /// the amended ask rather than the typed one. `#[serde(default)]` because
    /// checkpoints written before the scope stage existed deserialize too.
    #[serde(default)]
    pub scope_read: Option<String>,
    /// The owner's answer to a clarifying park, verbatim off the decision's
    /// note. Set in the same write that leaves the scope stage, so a crash
    /// between the answer and the checkpoint re-delivers the decision rather
    /// than losing the sentence.
    #[serde(default)]
    pub scope_answer: Option<String>,
    /// The written report, once the persona has produced it.
    pub report: Option<Report>,
    /// THE IDEMPOTENCY HANDLE for the one effect that cannot be undone.
    /// Written before the body is, so a re-entry writes into the artifact it
    /// already made rather than creating a second report.
    pub artifact_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub title: String,
    pub body: String,
    pub cited: u64,
    pub dropped: u64,
    pub ungrounded: u64,
}

/// One search query's outcome: the model's cited answer and its source list.
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub content: String,
    pub sources: Vec<SourceSeed>,
}

// ── Deps ─────────────────────────────────────────────────────────────────────

pub struct PlanQueriesArgs {
    pub run_id: String,
    pub agent_model: String,
    pub question: String,
    pub findings_so_far: Vec<String>,
    pub max: u64,
    /// The scope step's read of the ask plus the owner's clarifying answer,
    /// joined — or None on a run that scoped crisp with nothing to add, and on
    /// Recon, which never scopes.
    pub scope_note: Option<String>,
}

/// What the early-exit question is asked over at a round boundary. The
/// findings are the run's own notes, which is the only state that can answer
/// "do we have it yet" — the question is whether THESE answer THAT ask, not
/// whether the topic is exhausted.
pub struct EnoughArgs {
    pub run_id: String,
    pub question: String,
    pub scope_read: Option<String>,
    pub findings: Vec<String>,
    /// The round that just finished, 1-based, and the run's whole allowance.
    pub round: u64,
    pub rounds: u64,
    pub mode: ResearchDepth,
}

pub struct ScopeArgs {
    pub run_id: String,
    pub agent_model: String,
    pub question: String,
    pub mode: ResearchDepth,
}

/// One server-written turn in the run's discussion. The marker is the
/// idempotency key: a step that posted and died re-posts to the same marker
/// and gets the same message back, so a crash between saying something and
/// checkpointing it cannot double-say it.
pub struct PostTurnArgs {
    pub run_id: String,
    pub marker: String,
    pub body: String,
}

pub struct SearchArgs {
    pub run_id: String,
    pub model: String,
    /// The plan's supplier: set means the model is blind and the tool does the
    /// searching.
    pub supplier: Option<Supplier>,
    pub query: String,
}

pub struct SynthesizeArgs {
    pub run_id: String,
    pub agent_model: String,
    pub question: String,
    pub mode: ResearchDepth,
    pub sources: Vec<SynthSource>,
    pub findings: Vec<String>,
    pub search_failed: bool,
}

pub struct SynthOutcome {
    pub doc: String,
    pub ungrounded: u64,
}

pub struct CreateReportArgs {
    pub run_id: String,
    pub title: String,
    pub owner_user_id: Option<String>,
    pub requested_by: String,
    pub agent_label: String,
}

pub struct WriteReportArgs {
    pub artifact_id: String,
    pub body: String,
    pub owner_user_id: Option<String>,
    /// Did an ORG agent start this run (the row-derived ORG_AGENT_RUN test)?
    /// Decides REACH, where the owner decides governance: an org-agent run
    /// publishes org-visible however owned, a personal one goes private.
    pub org_run: bool,
    pub agent_label: String,
    /// The run's agent (fleet model id) — granted viewer on a personal
    /// report so the agent that wrote it can read it back.
    pub agent_model: String,
    pub member_ids: Vec<String>,
}

/// The editor grants a personal report lands with: everyone shared on the
/// run as editors, and the agent that ran it as a viewer. The toolkit's own
/// instructions tell that agent to read the report back with get_document,
/// and the brain already scopes a personal report to "them + their
/// assistant" — these grants are what make the artifacts plane agree with
/// both. (The pre-port TS behaved the same way and had the same gap.)
fn personal_report_grants(member_ids: &[String], agent_model: &str) -> Vec<EditorGrant> {
    let mut grants: Vec<EditorGrant> = member_ids
        .iter()
        .map(|id| EditorGrant {
            principal_type: "user".into(),
            principal_id: id.clone(),
            role: "editor".into(),
        })
        .collect();
    grants.push(EditorGrant {
        principal_type: "agent".into(),
        principal_id: agent_model.to_string(),
        role: "viewer".into(),
    });
    grants
}

pub struct IndexArgs {
    pub run_id: String,
    pub artifact_id: String,
    pub title: String,
    pub body: String,
    pub question: String,
    pub mode: ResearchDepth,
    pub owner_user_id: Option<String>,
    /// Same row-derived org-ness as WriteReportArgs carries: an org-agent
    /// run indexes ambient (orgWide) however owned; a personal one goes to
    /// the owner's private brain.
    pub org_run: bool,
}

pub struct NotifyArgs {
    pub owner_user_id: String,
    pub run_id: String,
    pub title: String,
    pub agent_label: String,
    pub mode: ResearchDepth,
    pub sources: u64,
}

pub struct FinishRowArgs {
    pub run_id: String,
    pub artifact_id: String,
    pub stats: Value,
}

pub type SearchPlanForFn =
    Arc<dyn Fn(ResearchDepth) -> BoxFuture<'static, Option<SearchPlan>> + Send + Sync>;
/// The scope call. None — not Err — is "no verdict": the Null policy's answer,
/// an infra failure, an unparseable reply. Scope never kills a run; the
/// caller's fallback is to proceed as crisp.
pub type ScopeAskFn =
    Arc<dyn Fn(ScopeArgs) -> BoxFuture<'static, Option<ScopeVerdict>> + Send + Sync>;
/// TRUE = the findings already answer the ask at the depth that was asked
/// for; write the report now and leave the remaining rounds unspent. False is
/// the budget's own answer — keep going — and so is every failure, every
/// silence and every judgment under the site's floor: this dep may only ever
/// SHORTEN a run, so having nothing to say costs the run nothing.
pub type EnoughFn = Arc<dyn Fn(EnoughArgs) -> BoxFuture<'static, bool> + Send + Sync>;
pub type PlanQueriesFn =
    Arc<dyn Fn(PlanQueriesArgs) -> BoxFuture<'static, Vec<String>> + Send + Sync>;
pub type SearchFn =
    Arc<dyn Fn(SearchArgs) -> BoxFuture<'static, Result<SearchHit, String>> + Send + Sync>;
pub type SynthesizeFn =
    Arc<dyn Fn(SynthesizeArgs) -> BoxFuture<'static, Result<SynthOutcome, String>> + Send + Sync>;
pub type AgentLabelFn = Arc<dyn Fn(&str) -> String + Send + Sync>;
pub type EnsureRowFn =
    Arc<dyn Fn(&str, ResearchInput) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;
pub type SourcesOfFn =
    Arc<dyn Fn(String) -> BoxFuture<'static, Result<Vec<ResearchSource>, String>> + Send + Sync>;
pub type RowExistsFn =
    Arc<dyn Fn(String) -> BoxFuture<'static, Result<bool, String>> + Send + Sync>;
pub type MemberIdsFn =
    Arc<dyn Fn(String) -> BoxFuture<'static, Result<Vec<String>, String>> + Send + Sync>;
/// Did an ORG agent start this run? The row answers (research.rs's
/// ORG_AGENT_RUN test) — derived at write time, never serialized on the
/// input, so a run in flight across a deploy resolves as correctly as one
/// started after it.
pub type OrgRunFn = Arc<dyn Fn(String) -> BoxFuture<'static, Result<bool, String>> + Send + Sync>;
pub type SaveSourcesFn = Arc<
    dyn Fn(String, Vec<ResearchSource>) -> BoxFuture<'static, Result<(), String>> + Send + Sync,
>;
pub type FinishRowFn =
    Arc<dyn Fn(FinishRowArgs) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;
pub type FailRowFn =
    Arc<dyn Fn(String, String) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;
pub type LinkedArtifactFn =
    Arc<dyn Fn(String) -> BoxFuture<'static, Result<Option<String>, String>> + Send + Sync>;
pub type CreateReportFn =
    Arc<dyn Fn(CreateReportArgs) -> BoxFuture<'static, Result<String, String>> + Send + Sync>;
pub type WriteReportFn =
    Arc<dyn Fn(WriteReportArgs) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;
pub type IndexFn = Arc<dyn Fn(IndexArgs) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;
pub type NotifyFn = Arc<dyn Fn(NotifyArgs) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;
/// The run's discussion, if it has one. Ownerless org runs and rows that
/// predate the eager conversation never do.
pub type ConversationOfFn =
    Arc<dyn Fn(String) -> BoxFuture<'static, Result<Option<String>, String>> + Send + Sync>;
/// Say a turn into the run's discussion, idempotently on the marker. Ok on a
/// run with no discussion — the turn is a courtesy, never a gate.
pub type PostToConversationFn =
    Arc<dyn Fn(PostTurnArgs) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;

/// Every edge the run touches, each overridable, so tests drive whole runs —
/// including a reclaim — with no database, no Redis and no model.
#[derive(Clone)]
pub struct ResearchRunDeps {
    /// The whole plan, not just the model: it says which PATH the run's
    /// searches take. None = this install cannot prove search for anything,
    /// and the run refuses to start rather than pay a blind model to answer
    /// from memory.
    pub search_plan_for: SearchPlanForFn,
    /// The persona judges the ask before anything is planned. None means
    /// "no verdict" and the run proceeds as crisp — see ScopeAskFn.
    pub scope_ask: ScopeAskFn,
    /// IS THAT ENOUGH? Asked at a round boundary with rounds still to spend.
    /// The budget's own answer is "keep going", so this dep is only ever
    /// consulted for permission to stop early — see EnoughFn.
    pub enough: EnoughFn,
    /// The persona plans a round. Never fails — a failed plan is one lost
    /// round, and an empty list is the persona saying the question is
    /// saturated.
    pub plan_queries: PlanQueriesFn,
    /// One query against the search model. ERRS on a dead query, which costs
    /// one angle rather than the run.
    pub search: SearchFn,
    /// The persona writes the document. Errs on an unusable reply.
    pub synthesize: SynthesizeFn,
    pub agent_label: AgentLabelFn,
    /// Write the domain record if it is not there. Idempotent on the id.
    pub ensure_row: EnsureRowFn,
    /// The parent report's numbered sources, for a follow-up.
    pub sources_of: SourcesOfFn,
    /// Is the domain record still there? DELETE /api/research/{id} removes it,
    /// and that is the product's "stop this" — a run that kept spending after
    /// it would be billing a person for a thing they threw away.
    pub row_exists: RowExistsFn,
    pub member_ids: MemberIdsFn,
    /// Org-ness of the run, from the row (see OrgRunFn). The Save and Publish
    /// steps both ask — a resume between them must re-derive, not trust a
    /// checkpoint, because the answer rides no serialized state.
    pub org_run: OrgRunFn,
    pub save_sources: SaveSourcesFn,
    pub finish_row: FinishRowFn,
    /// Mirror a failure onto the domain record. See `mirror_failure`.
    pub fail_row: FailRowFn,
    /// The artifact already linked to this run, if a previous entry made one.
    pub linked_artifact: LinkedArtifactFn,
    /// Create the report artifact AND link it to the run, in that order and
    /// with nothing between them: the link is what makes the id findable by
    /// the next entry, so the window in which a crash costs a second artifact
    /// is one statement wide.
    pub create_report: CreateReportFn,
    pub write_report: WriteReportFn,
    pub index: IndexFn,
    pub notify: NotifyFn,
    /// The run's discussion, for the scope step's clarifying questions and the
    /// publish step's report-ready turn.
    pub conversation_of: ConversationOfFn,
    /// One idempotent agent turn in that discussion.
    pub post_to_conversation: PostToConversationFn,
}

// ── The real model edges ─────────────────────────────────────────────────────

/// ONE QUERY'S BUDGET inside the search step. The step's `max_step_ms` is
/// eleven minutes and the driver files a step that blows it as an error that
/// is never retried — yet one search is up to three tool rounds (a model
/// turn plus tool calls each) and a closing turn, with no bound of its own,
/// so a slow supplier could realistically exceed the step. Nine minutes
/// leaves the step room for the round-boundary `enough` judgment and the
/// checkpoint write; a query that runs past it is cut, checkpointed, and
/// asked again from the same cursor (bounded by `MAX_SEARCH_TIMEOUTS`), which
/// is a retry the run survives rather than an error row.
pub const SEARCH_CALL_BUDGET: Duration = Duration::from_millis(9 * 60_000);
/// Re-entries of one query after a budget cut before it counts as failed.
pub const MAX_SEARCH_TIMEOUTS: u64 = 2;

async fn search_stage(state: &AppState, args: SearchArgs) -> Result<SearchHit, String> {
    let sink: SearchSink = Arc::new(std::sync::Mutex::new(Vec::new()));
    let transport = match &args.supplier {
        Some(supplier) => tool_search_transport(
            state.clone(),
            args.run_id.clone(),
            sink.clone(),
            supplier.clone(),
            ToolSearchDeps {
                call_tool: None,
                base: None,
            },
        ),
        None => search_transport(state.clone(), args.run_id.clone(), sink.clone()),
    };
    let mut deps = harness_real_deps(state);
    deps.transport = transport;
    let run = run_harness(
        state,
        &search_harness(),
        &json!({ "query": args.query }),
        RunContext {
            caller: format!("research:{}", args.run_id),
            model: Some(args.model.clone()),
            deps: Some(Arc::new(deps)),
            ..Default::default()
        },
    )
    .await
    .map_err(|e| e.0)?;
    // `search_harness` declares `OnFailure::Throw` and the runner honors it on
    // every path that fails to produce a value — the transport and the pre-call
    // ones included — so this is a TYPE narrowing rather than a second copy of
    // the policy.
    let Some(Value::String(content)) = run.value else {
        return Err(run
            .error
            .unwrap_or_else(|| format!("search stage produced nothing on \"{}\"", args.model)));
    };
    let sources = sink
        .lock()
        .expect("the search sink is never held across an await")
        .iter()
        .cloned()
        .map(|s| SourceSeed {
            url: s.url,
            title: s.title,
            snippet: s.snippet,
        })
        .collect();
    Ok(SearchHit { content, sources })
}

async fn scope_stage(state: &AppState, args: ScopeArgs) -> Option<ScopeVerdict> {
    let input = serde_json::to_value(ScopeInput {
        question: args.question.clone(),
        mode: args.mode,
    })
    .ok()?;
    let run = run_harness(
        state,
        &scope_harness(),
        &input,
        RunContext {
            caller: format!("research:{}", args.run_id),
            model: Some(args.agent_model),
            ledger: Some(RunLedger {
                source: Some(LedgerSource::Research),
                ref_id: Some(args.run_id),
                task_id: None,
            }),
            ..Default::default()
        },
    )
    .await
    // The Null policy means the harness itself never throws; the arms here
    // are the transport's failures, and they get the same answer.
    .ok()?;
    let verdict: Option<ScopeVerdict> = run.value.and_then(|v| serde_json::from_value(v).ok());
    let mode = format!("{:?}", args.mode).to_lowercase();

    // MEASURED ALWAYS, ACTED ON IN EXACTLY ONE DIRECTION. `crisp` is a boolean
    // a text model wrote with no number on it, and a Noul is exactly that
    // question — but the verdict is coupled to its prose (`questions` is
    // non-empty exactly when `crisp` is false, and both halves are posted into
    // the run's discussion), so a typed answer cannot replace it wholesale.
    // What it can do is one-sided, below: a confident yes on a vague verdict
    // keeps the read and drops the questions, which spares a person a park
    // they did not need. The other direction has nothing to offer — a
    // manufactured vague verdict would need questions to ask, and the typed
    // answer has none. See `talaria_decide::scope`.
    //
    // The comparison row is written for every verdict either way, detached and
    // after the verdict is decided: an agreement rate computed over only the
    // half that was not overridden is not one. With the port off there is no
    // question and so no row — `record_measured` is that rule.
    if let Some(v) = verdict.as_ref() {
        let (state, question) = (state.clone(), args.question.clone());
        let mode = mode.clone();
        let baseline = talaria_decide::scope::baseline_of(v.crisp);
        tokio::spawn(async move {
            let http = talaria_retrieval_http::real_http();
            let judged = talaria_decide::scope::judge_crisp(&state, &http, &question, &mode).await;
            talaria_decide::shadow::record_measured(
                &state.pg,
                &talaria_decide::shadow::Compare {
                    site: talaria_decide::scope::SITE,
                    // The ask itself is a person's sentence; the ledger points
                    // at the run instead, which a reader can open under the
                    // permissions it already has.
                    subject_ref: Some(baseline.clone()),
                    baseline,
                    agrees: talaria_decide::shadow::noul_agrees,
                },
                &judged,
            )
            .await;
        });
    }

    // THE ONE DIRECTION. The run parks exactly when the verdict is not crisp
    // AND carries questions to ask, so that is the only verdict worth asking
    // the port about and the only one the judgment is spent on.
    // `crisp_override` is the site's own door (judge, then `acted`), so a port
    // that is off, unsure or under its floor answers false and the run parks
    // as it does today.
    //
    // THE PRICE, stated: on that path the question is asked twice — once
    // detached for the ledger, once here to decide. That is what leaving the
    // measurement untouched costs while the override is on trial, and the
    // vague verdict is the rare one.
    if let Some(v) = verdict
        .as_ref()
        .filter(|v| !v.crisp && !v.questions.is_empty())
        && talaria_decide::scope::crisp_override(
            state,
            &talaria_retrieval_http::real_http(),
            &args.question,
            &mode,
        )
        .await
    {
        return Some(ScopeVerdict {
            crisp: true,
            read: v.read.clone(),
            questions: Vec::new(),
        });
    }
    verdict
}

async fn plan_stage(state: &AppState, args: PlanQueriesArgs) -> Vec<String> {
    let input = json!({
        "question": args.question,
        "max": args.max,
        "findingsSoFar": args.findings_so_far,
        "scopeNote": args.scope_note,
    });
    let run = run_harness(
        state,
        &queries_harness(),
        &input,
        RunContext {
            // Both persona stages of a run carry the same attribution — the
            // search stages meter themselves through the gateway. An expedition
            // plans up to three times, so leaving this off would make the
            // planning half of a run's cost the half nobody could find.
            caller: format!("research:{}", args.run_id),
            model: Some(args.agent_model),
            ledger: Some(RunLedger {
                source: Some(LedgerSource::Research),
                ref_id: Some(args.run_id),
                task_id: None,
            }),
            ..Default::default()
        },
    )
    .await;
    let Ok(run) = run else {
        // A null-policy harness never takes the thrown half; the map is the
        // type's demand, and one lost round is the contract's answer.
        return Vec::new();
    };
    if let Some(Value::Array(items)) = &run.value {
        let queries: Vec<String> = items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        return clamp_queries(&queries, args.max as usize);
    }
    if let Some(raw) = &run.raw
        && run.findings.is_empty()
    {
        return clamp_queries(&queries_from_lines(raw), args.max as usize);
    }
    Vec::new()
}

async fn synthesis_stage(state: &AppState, args: SynthesizeArgs) -> Result<SynthOutcome, String> {
    let input = serde_json::to_value(SynthesisInput {
        question: args.question,
        mode: args.mode,
        sources: args.sources,
        findings: args.findings,
        search_failed: args.search_failed,
    })
    .map_err(|e| e.to_string())?;
    let run = run_harness(
        state,
        &synthesis_harness(),
        &input,
        RunContext {
            // `source: research` + the run id is what makes a run's COST
            // answerable: the persona stages meter as research and not as an
            // ownerless chat turn.
            caller: format!("research:{}", args.run_id),
            model: Some(args.agent_model),
            ledger: Some(RunLedger {
                source: Some(LedgerSource::Research),
                ref_id: Some(args.run_id),
                task_id: None,
            }),
            ..Default::default()
        },
    )
    .await
    .map_err(|e| e.0)?;
    // A TYPE NARROWING, not a policy — `synthesis_harness` declares
    // `OnFailure::Throw`. It used to be a policy restated by hand, and the
    // `?? ''` it defended with saved an artifact containing only the Sources
    // list, marked the run done, indexed the empty report and notified the
    // requester.
    let Some(Value::String(doc)) = run.value else {
        return Err(run
            .error
            .unwrap_or_else(|| "the report came back empty".into()));
    };
    // Filtered to `ungrounded_ref` because `findings` also carries the
    // `secret_leak`/`pii_leak` hits, and this number has one meaning on the
    // research surface: how many links this model asserted that no search
    // result backs.
    let ungrounded = run
        .findings
        .iter()
        .filter(|f| f.check == "ungrounded_ref")
        .count() as u64;
    Ok(SynthOutcome { doc, ungrounded })
}

// ── The real domain edges ────────────────────────────────────────────────────

fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// The real edges. `state` carries the pool the domain rows write through and
/// the harness assembly the three model stages run over.
pub fn real_research_deps(state: AppState) -> ResearchRunDeps {
    let st_plan = state.clone();
    let st_scope = state.clone();
    let st_enough = state.clone();
    let st_plan_q = state.clone();
    let st_search = state.clone();
    let st_synth = state.clone();
    let st_ensure = state.clone();
    let st_sources = state.clone();
    let st_exists = state.clone();
    let st_members = state.clone();
    let st_save = state.clone();
    let st_finish = state.clone();
    let st_fail = state.clone();
    let st_linked = state.clone();
    let st_create = state.clone();
    let st_write = state.clone();
    let st_index = state.clone();
    let st_org = state.clone();
    let st_notify = state.clone();
    let st_conv = state.clone();
    let st_post = state;

    ResearchRunDeps {
        search_plan_for: Arc::new(move |mode| {
            let pg = st_plan.pg.clone();
            Box::pin(async move { plan_search(&pg, mode).await })
        }),
        scope_ask: Arc::new(move |args| {
            let state = st_scope.clone();
            Box::pin(async move { scope_stage(&state, args).await })
        }),
        enough: Arc::new(move |args: EnoughArgs| {
            let state = st_enough.clone();
            Box::pin(async move {
                // THE SITE'S OWN DOOR, not a second spelling of it:
                // `enough_now` asks, records the comparison (every answer,
                // including the silences and the ones under the floor — an
                // agreement rate over the acted-on half is not one) and only
                // then reads `acted`. Writing that sequence out here instead
                // is how the ledger and the behaviour come to disagree about
                // what this site did.
                talaria_decide::enough::enough_now(
                    &state,
                    &talaria_retrieval_http::real_http(),
                    &args.run_id,
                    &args.question,
                    args.scope_read.as_deref(),
                    &args.findings,
                    args.round,
                    args.rounds,
                    depth_str(args.mode),
                )
                .await
            })
        }),
        plan_queries: Arc::new(move |args| {
            let state = st_plan_q.clone();
            Box::pin(async move { plan_stage(&state, args).await })
        }),
        search: Arc::new(move |args| {
            let state = st_search.clone();
            Box::pin(async move { search_stage(&state, args).await })
        }),
        synthesize: Arc::new(move |args| {
            let state = st_synth.clone();
            Box::pin(async move { synthesis_stage(&state, args).await })
        }),
        agent_label: Arc::new(|model: &str| describe_agent(model).label),

        ensure_row: Arc::new(move |run_id: &str, input: ResearchInput| {
            let pg = st_ensure.pg.clone();
            let run_id = run_id.to_string();
            Box::pin(async move {
                // The run row is written first, so this is the recovery path
                // for a process that died between the two inserts. `on
                // conflict do nothing` because the ordinary path is
                // `start_research` having already written it — and because a
                // DELETED run must not be resurrected by a later step, which is
                // why this only ever runs at the very first step.
                sqlx::query(
                    "insert into research_runs \
                     (id, owner_user_id, requested_by, agent_model, mode, question, parent_run_id) \
                     values ($1::uuid, $2::uuid, $3, $4, $5, $6, $7::uuid) \
                     on conflict (id) do nothing",
                )
                .bind(&run_id)
                .bind(&input.owner_user_id)
                .bind(&input.requested_by)
                .bind(&input.agent_model)
                .bind(depth_str(input.mode))
                .bind(&input.question)
                .bind(&input.parent_run_id)
                .execute(&pg)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
            })
        }),

        sources_of: Arc::new(move |run_id: String| {
            let pg = st_sources.pg.clone();
            Box::pin(async move {
                let rows: Vec<(i32, String, Option<String>, Option<String>)> = sqlx::query_as(
                    "select idx, url, title, snippet from research_sources \
                     where run_id = $1::uuid order by idx asc",
                )
                .bind(&run_id)
                .fetch_all(&pg)
                .await
                .map_err(|e| e.to_string())?;
                Ok(rows
                    .into_iter()
                    .map(|(idx, url, title, snippet)| ResearchSource {
                        idx: idx.max(0) as u64,
                        url,
                        title,
                        snippet,
                    })
                    .collect())
            })
        }),

        row_exists: Arc::new(move |run_id: String| {
            let pg = st_exists.pg.clone();
            Box::pin(async move {
                let row: Option<(i32,)> =
                    sqlx::query_as("select 1 from research_runs where id = $1::uuid")
                        .bind(&run_id)
                        .fetch_optional(&pg)
                        .await
                        .map_err(|e| e.to_string())?;
                Ok(row.is_some())
            })
        }),

        member_ids: Arc::new(move |run_id: String| {
            let pg = st_members.pg.clone();
            Box::pin(async move {
                let rows: Vec<(String,)> = sqlx::query_as(
                    "select user_id::text from research_members where run_id = $1::uuid",
                )
                .bind(&run_id)
                .fetch_all(&pg)
                .await
                .map_err(|e| e.to_string())?;
                Ok(rows.into_iter().map(|(id,)| id).collect())
            })
        }),

        org_run: Arc::new(move |run_id: String| {
            let pg = st_org.pg.clone();
            Box::pin(async move {
                crate::is_org_agent_run(&pg, &run_id)
                    .await
                    .map_err(|e| e.to_string())
            })
        }),

        save_sources: Arc::new(move |run_id: String, sources: Vec<ResearchSource>| {
            let pg = st_save.pg.clone();
            Box::pin(async move {
                for s in &sources {
                    sqlx::query(
                        "insert into research_sources (run_id, idx, url, title, snippet) \
                         values ($1::uuid, $2, $3, $4, $5) on conflict do nothing",
                    )
                    .bind(&run_id)
                    .bind(s.idx as i64)
                    .bind(&s.url)
                    .bind(&s.title)
                    .bind(&s.snippet)
                    .execute(&pg)
                    .await
                    .map_err(|e| e.to_string())?;
                }
                Ok(())
            })
        }),

        finish_row: Arc::new(move |args: FinishRowArgs| {
            let pg = st_finish.pg.clone();
            Box::pin(async move {
                // `status` is written here and in `fail_row` and NOWHERE else.
                // It is the TERMINAL OUTCOME, kept as a column because
                // /api/research's duplicate-question check reads it in raw SQL.
                // `error = null` because a run that finishes after a failed
                // attempt must not keep the old attempt's sentence.
                sqlx::query(
                    "update research_runs set status = 'done', phase = null, error = null, \
                     artifact_id = $2::uuid, stats = $3::jsonb, updated_at = now(), \
                     completed_at = now() where id = $1::uuid",
                )
                .bind(&args.run_id)
                .bind(&args.artifact_id)
                .bind(&args.stats)
                .execute(&pg)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
            })
        }),

        fail_row: Arc::new(move |run_id: String, error: String| {
            let pg = st_fail.pg.clone();
            Box::pin(async move {
                let bounded = truncate_chars(&error, 2000);
                sqlx::query(
                    "update research_runs set status = 'error', phase = null, error = $2, \
                     updated_at = now() where id = $1::uuid and status <> 'done'",
                )
                .bind(&run_id)
                .bind(&bounded)
                .execute(&pg)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
            })
        }),

        linked_artifact: Arc::new(move |run_id: String| {
            let pg = st_linked.pg.clone();
            Box::pin(async move {
                let row: Option<(String,)> = sqlx::query_as(
                    "select artifact_id::text from artifact_links \
                     where target_type = 'research' and target_id = $1 limit 1",
                )
                .bind(&run_id)
                .fetch_optional(&pg)
                .await
                .map_err(|e| e.to_string())?;
                Ok(row.map(|(id,)| id))
            })
        }),

        create_report: Arc::new(move |args: CreateReportArgs| {
            let pg = st_create.pg.clone();
            Box::pin(async move {
                let folder =
                    agent_category_folder(&pg, &args.agent_label, "Research", &args.requested_by)
                        .await;
                let artifact = create_artifact(
                    &pg,
                    Some("doc"),
                    Some(&args.title),
                    &args.requested_by,
                    args.owner_user_id.as_deref(),
                    folder.as_deref(),
                )
                .await
                .map_err(|e| e.to_string())?;
                // IMMEDIATELY, and with nothing between: the link is the handle
                // a re-entry finds the artifact by, so every statement between
                // the create and it is another statement wide the "two reports"
                // window gets.
                attach_artifact(
                    &pg,
                    &artifact.id,
                    "research",
                    &args.run_id,
                    &args.agent_label,
                )
                .await
                .map_err(|e| e.to_string())?;
                Ok(artifact.id)
            })
        }),

        write_report: Arc::new(move |args: WriteReportArgs| {
            let pg = st_write.pg.clone();
            Box::pin(async move {
                // TWO facts, deliberately two different questions. The OWNER
                // decides governance — whose row the report is, who shares or
                // deletes it. ORG-NESS decides reach: an org-agent run
                // publishes org-visible however owned (the ladder's human
                // governs it instead of an allow-list), while a personal run —
                // a person's own ask, or their assistant's — stays PRIVATE to
                // them, with the run's members granted editor on the doc:
                // sharing the run is the only way anyone else sees it.
                let org_reach = args.org_run || args.owner_user_id.is_none();
                save_artifact(
                    &pg,
                    &args.artifact_id,
                    SaveArtifactPatch {
                        body: Some(&args.body),
                        visibility: Some(if org_reach { "org" } else { "private" }),
                        ..Default::default()
                    },
                    &args.agent_label,
                )
                .await
                .map_err(|e| e.to_string())?;
                if !org_reach {
                    // A report that is saved must not fail its run because a
                    // share could not land.
                    let _ = set_editors(
                        &pg,
                        "artifact",
                        &args.artifact_id,
                        &personal_report_grants(&args.member_ids, &args.agent_model),
                    )
                    .await;
                }
                Ok(())
            })
        }),

        index: Arc::new(move |args: IndexArgs| {
            let pg = st_index.pg.clone();
            Box::pin(async move {
                // Placement follows org-ness, not ownership: an org-agent
                // run's report goes to the ambient index (marked orgWide so
                // scopes actually match it) however owned; a personal run's
                // goes to the owner's private brain (them + their assistant).
                let org_reach = args.org_run || args.owner_user_id.is_none();
                let mut payload = serde_json::Map::new();
                payload.insert("runId".into(), json!(args.run_id));
                payload.insert("question".into(), json!(args.question));
                payload.insert("mode".into(), json!(depth_str(args.mode)));
                if org_reach {
                    payload.insert("orgWide".into(), json!(true));
                }
                let doc = IndexDoc {
                    source_type: "research".into(),
                    source_id: args.artifact_id.clone(),
                    title: Some(args.title.clone()),
                    text: format!("{}\n\n{}", args.title, args.body),
                    payload: Some(payload),
                    // The run's own path, never a query param — Research
                    // selects by path segment, and an href here is what a
                    // retrieval hit hands the clicker.
                    href: Some(format!("/research/{}", args.run_id)),
                };
                let qd = qdrant::real_deps();
                let ed = embed::real_deps();
                match &args.owner_user_id {
                    Some(owner) if !org_reach => {
                        // index_personal swallows its own failures whole-body —
                        // a report that exists but is unfindable is not a
                        // failed report.
                        index_personal(&pg, &qd, &ed, owner, &doc).await;
                        Ok(())
                    }
                    _ => index_activity(&pg, &qd, &ed, &doc).await,
                }
            })
        }),

        notify: Arc::new(move |args: NotifyArgs| {
            let st = st_notify.clone();
            Box::pin(async move {
                let deps = NotifyDeps::publishing(st.pg.clone(), st.redis().await.ok());
                add_notification_with(
                    &deps,
                    &args.owner_user_id,
                    &NotificationInput {
                        kind: "research",
                        title: &format!("Research ready: {}", truncate_chars(&args.title, 120)),
                        body: Some(&format!(
                            "{} finished {}: {} sources",
                            args.agent_label,
                            match args.mode {
                                ResearchDepth::Recon => "a recon",
                                ResearchDepth::Brief => "a brief",
                                ResearchDepth::Expedition => "an expedition",
                            },
                            args.sources
                        )),
                        // The run's own path: /research/<id>. This href is
                        // what the inbox card and the notification email link
                        // at, and Research opens a selection from the path
                        // only — the `?r=` form landed people on the bare
                        // view with nothing selected. Rows written before the
                        // fix are repaired by migration; emails already sent
                        // are caught by AppLayout's legacy redirect.
                        href: Some(&format!("/research/{}", args.run_id)),
                    },
                    // About the run, so the center groups its rows by it.
                    &NotifyMeta {
                        entity: Some(NotifyEntity::new(
                            entity::RESEARCH_RUN,
                            args.run_id.as_str(),
                        )),
                        ..Default::default()
                    },
                )
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
            })
        }),

        conversation_of: Arc::new(move |run_id: String| {
            let pg = st_conv.pg.clone();
            Box::pin(async move {
                crate::conversation_of_run(&pg, &run_id)
                    .await
                    .map_err(|e| e.to_string())
            })
        }),

        post_to_conversation: Arc::new(move |args: PostTurnArgs| {
            let pg = st_post.pg.clone();
            Box::pin(async move {
                // No discussion, no turn — the report-ready announcement and
                // the scope questions are courtesies the run extends to the
                // people already talking about it, and an ownerless run (or a
                // row from before conversations existed) simply skips them.
                let Some(conversation) = crate::conversation_of_run(&pg, &args.run_id)
                    .await
                    .map_err(|e| e.to_string())?
                else {
                    return Ok(());
                };
                talaria_conversations::post_agent_turn(&pg, &conversation, &args.marker, &args.body)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
        }),
    }
}

// ── The step ─────────────────────────────────────────────────────────────────

/// The sentence a run with nothing citable ends on — the same words the
/// pre-parking version threw, so the error a user sees never got softer.
const NO_SOURCES: &str = "no sources found. Search returned nothing citable.";

/// How many times the run re-searches on its own before ending. Two retries:
/// the transient outage, and the one after it.
const MAX_NO_SOURCE_RETRIES: u64 = 2;

/// Risk 2, stated as a function. `max_step_ms` and a lost lease abort by
/// REJECTING a race — nothing stops a future that ignores its signal — so a
/// step can be re-entered on another instance while this one is still in
/// flight. Called before every outward call so the abandoned copy stops
/// spending rather than racing its successor to the same checkpoint.
fn stop_if_abandoned(ctx: &RunStepContext) -> Result<(), String> {
    if ctx.signal.is_aborted() {
        Err(
            "the driver abandoned this step; another instance resumes from the last checkpoint"
                .into(),
        )
    } else {
        Ok(())
    }
}

/// How round one starts, in one place because it happens twice: at `begin`,
/// and again when the run re-searches after a round that found nothing.
/// Recon asks the question itself — one pass, no planner call — and every
/// other mode plans its angles first. Two spellings of that would mean a
/// retried recon quietly acquiring a planning stage the mode does not have.
fn first_round(input: &ResearchInput) -> (ResearchStage, Vec<String>) {
    if input.mode == ResearchDepth::Recon {
        (ResearchStage::Search, vec![input.question.clone()])
    } else {
        (ResearchStage::Plan, Vec::new())
    }
}

/// The sources the REPORT may stand on, when the `sources` dial set a
/// ceiling. LOWEST INDEX FIRST, and that is the whole of the choice: [1] is
/// the first thing the run found, the findings handed to synthesis cite the
/// early numbers most, and a cap that kept the tail would hand the writer a
/// source list its own notes never refer to.
///
/// Zero is no cap (an older deploy's checkpoint). And the cap bounds the
/// REPORT, not the record: `save_sources` still writes every source the run
/// consulted, so the citation rows say what was read and the report says what
/// it stands on.
fn capped(sources: &[ResearchSource], max: u64) -> Vec<ResearchSource> {
    if max == 0 || sources.len() as u64 <= max {
        return sources.to_vec();
    }
    let mut kept = sources.to_vec();
    kept.sort_by_key(|s| s.idx);
    kept.truncate(max as usize);
    kept
}

/// The report-side marker grammar. TWO digits — deliberately narrower than
/// the REGISTRY's marker grammar (`source_registry::MARKER_RE`), which is
/// three because an expedition's global numbering can pass [99], while this
/// file's own three regexes (cleanup, dropped, cited) were never widened with
/// it. Kept at {1,2} on purpose: widening here would change report bytes (a
/// [100] marker that today survives the strip would start being counted and
/// stripped), and stable report bytes outrank the latent inconsistency. The
/// registry test file documents the same gap.
static REPORT_MARKER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[(\d{1,2})\]").expect("the marker grammar compiles"));

/// Strip a wrapping code fence — `^```[a-z]*\n?` at the very start or `\n?```$`
/// at the very end, the only two places a fence can be an artifact rather than
/// content.
static FENCE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^```[a-z]*\n?|\n?```$").expect("the fence grammar compiles"));

static H1_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^# (.+)$").expect("the title grammar compiles"));

/// Keep only markers that resolve; drop everything else.
fn cleanup_markers(doc: &str, known: &HashSet<u64>) -> String {
    let unfenced = FENCE_RE.replace_all(doc.trim(), "");
    REPORT_MARKER_RE
        .replace_all(&unfenced, |caps: &regex::Captures| {
            let n: u64 = caps[1].parse().unwrap_or(0);
            if known.contains(&n) {
                caps[0].to_string()
            } else {
                String::new()
            }
        })
        .into_owned()
}

fn marker_nums(doc: &str) -> Vec<u64> {
    REPORT_MARKER_RE
        .captures_iter(doc)
        .map(|c| c[1].parse().unwrap_or(0))
        .collect()
}

fn title_of(cleaned: &str, question: &str) -> String {
    H1_RE
        .captures(cleaned)
        .map(|c| c[1].trim().to_string())
        .unwrap_or_else(|| format!("Research: {}", truncate_chars(question, 80)))
}

fn stage_str(stage: ResearchStage) -> &'static str {
    match stage {
        ResearchStage::Scope => "scope",
        ResearchStage::Plan => "plan",
        ResearchStage::Search => "search",
        ResearchStage::Synthesize => "synthesize",
        ResearchStage::Artifact => "artifact",
        ResearchStage::Save => "save",
        ResearchStage::Publish => "publish",
    }
}

/// Serialize the next checkpoint for a `Next` — clone-and-mutate at each
/// branch, which is why every branch builds its `next` from `cp.clone()` and
/// nothing here needs a Default.
fn step_next(cp: &ResearchCheckpoint, phase: &str) -> Result<StepResult, String> {
    Ok(StepResult::Next {
        checkpoint: serde_json::to_value(cp).map_err(|e| e.to_string())?,
        phase: Some(phase.to_string()),
    })
}

async fn advance(
    ctx: &RunStepContext,
    deps: &ResearchRunDeps,
    input: &ResearchInput,
    cp: &ResearchCheckpoint,
) -> Result<StepResult, String> {
    let run_id = ctx.run.id.clone();

    // DELETE on /api/research/{id} removes the domain record and is the only
    // stop button research has. Checked once per step rather than per call: it
    // costs one indexed read and it is the difference between "I deleted that"
    // and a run that goes on billing searches for a report nobody will ever
    // open.
    if !(deps.row_exists)(run_id.clone()).await? {
        tracing::info!(
            "[runs/research] {run_id}: the research record is gone (deleted) — stopping at stage \"{}\"",
            stage_str(cp.stage)
        );
        return Ok(StepResult::Done {
            result: json!({ "deleted": true }),
        });
    }

    match cp.stage {
        // ── scope: ONE cheap call, the run's only park ─────────────────────
        ResearchStage::Scope => {
            // The answered park arrives through ctx.decision — the chat plane
            // spent the owner's reply on decide(), and the driver re-delivers
            // it until a step checkpoints past it. Keyed, because a decision
            // from some other question must not be mistaken for the answer.
            if let Some(answer) = ctx.decision.as_ref().filter(|a| a.key == "scope") {
                stop_if_abandoned(ctx)?;
                (deps.post_to_conversation)(PostTurnArgs {
                    run_id: run_id.clone(),
                    marker: format!("{run_id}:scope-ack"),
                    body: "Folding that in — starting the run now.".to_string(),
                })
                .await?;
                let mut next = cp.clone();
                next.stage = ResearchStage::Plan;
                next.scope_answer = answer.note.clone();
                return step_next(&next, "starting the run");
            }
            // A checkpoint that already carries the read never re-scopes — it
            // is the crash window between the read's checkpoint and the
            // stage's write closing, and the run owes nobody a second opinion.
            if cp.scope_read.is_some() {
                let mut next = cp.clone();
                next.stage = ResearchStage::Plan;
                return step_next(&next, "starting the run");
            }
            (ctx.log)("reading the ask".to_string());
            stop_if_abandoned(ctx)?;
            let verdict = (deps.scope_ask)(ScopeArgs {
                run_id: run_id.clone(),
                agent_model: input.agent_model.clone(),
                question: input.question.clone(),
                mode: input.mode,
            })
            .await;
            // No verdict is the pre-scoper behavior: proceed, with a plain
            // read so the planner still gets the amended-ask treatment and
            // the discussion still hears the agent start.
            let (read, questions) = match verdict {
                Some(v) => (v.read, if v.crisp { Vec::new() } else { v.questions }),
                None => ("On it.".to_string(), Vec::new()),
            };
            let conversation = (deps.conversation_of)(run_id.clone()).await?;
            if questions.is_empty() {
                (deps.post_to_conversation)(PostTurnArgs {
                    run_id: run_id.clone(),
                    marker: format!("{run_id}:scope"),
                    body: read.clone(),
                })
                .await?;
                let mut next = cp.clone();
                next.stage = ResearchStage::Plan;
                next.scope_read = Some(read);
                return step_next(&next, "starting the run");
            }
            // VAGUE, AND SOMEBODY TO ASK. The questions go to the discussion
            // the person is already looking at, and the park is free-text:
            // the answer is their next sentence there, not a button. THE
            // MARKER IS THE CRASH GUARD — the step that posted these
            // questions and died before the Decide landed re-posts to the
            // same marker and gets the same turn back, so the person sees one
            // set of questions however many times the step ran.
            let numbered = questions
                .iter()
                .enumerate()
                .map(|(i, q)| format!("{}. {q}", i + 1))
                .collect::<Vec<_>>()
                .join("\n");
            (deps.post_to_conversation)(PostTurnArgs {
                run_id: run_id.clone(),
                marker: format!("{run_id}:scope"),
                body: format!(
                    "{read}\n\n{numbered}\n\nAnswer in this discussion and the run starts."
                ),
            })
            .await?;
            match conversation {
                Some(_) => Ok(StepResult::Decide {
                    question: DecisionRequest {
                        key: "scope".into(),
                        question: format!("Before this run starts: {read}"),
                        detail: None,
                        options: vec![DecisionOption {
                            id: "answered".into(),
                            label: "Answered".into(),
                            detail: None,
                        }],
                        free_text: true,
                        href: Some(format!("/research/{run_id}")),
                    },
                }),
                // Vague with nobody to ask — an ownerless run has no
                // discussion and no owner to park on. The run proceeds on its
                // read of the ask, which is what ownerless runs did before
                // the scope stage existed.
                None => {
                    let mut next = cp.clone();
                    next.stage = ResearchStage::Plan;
                    next.scope_read = Some(read);
                    step_next(&next, "starting the run")
                }
            }
        }

        // ── plan: ONE persona call ─────────────────────────────────────────
        ResearchStage::Plan => {
            if cp.round > cp.rounds {
                let mut next = cp.clone();
                next.stage = ResearchStage::Synthesize;
                return step_next(&next, "writing the report");
            }
            (ctx.log)(if cp.round == 1 {
                "planning search angles".to_string()
            } else {
                format!("round {}: chasing gaps", cp.round)
            });
            stop_if_abandoned(ctx)?;
            let plan = (deps.plan_queries)(PlanQueriesArgs {
                run_id: run_id.clone(),
                agent_model: input.agent_model.clone(),
                question: input.question.clone(),
                // Round 1 plans from the question; later rounds plan against
                // what is already known, which is what makes an expedition
                // iterative.
                findings_so_far: if cp.round == 1 {
                    Vec::new()
                } else {
                    cp.findings.clone()
                },
                // The scope read and the owner's answer, joined: the plan is
                // aimed at the ask as amended, and a plan that re-opens what
                // the person already answered is the failure the scope step
                // exists to prevent.
                scope_note: match (&cp.scope_read, &cp.scope_answer) {
                    (Some(r), Some(a)) => Some(format!("{r}\n\nThe person answered: {a}")),
                    (Some(r), None) => Some(r.clone()),
                    (None, Some(a)) => Some(format!("The person answered: {a}")),
                    (None, None) => None,
                },
                max: cp.per_round,
            })
            .await;
            // An empty plan is the persona saying the question is saturated —
            // a reason to synthesize, never a failure. `round = rounds + 1`
            // so a re-entry into plan falls straight through to synthesize
            // instead of planning a round the persona just declined.
            if plan.is_empty() {
                let mut next = cp.clone();
                next.stage = ResearchStage::Synthesize;
                next.round = cp.rounds + 1;
                return step_next(&next, "writing the report");
            }
            let n = plan.len();
            let mut next = cp.clone();
            next.stage = ResearchStage::Search;
            next.plan = plan;
            next.done = 0;
            step_next(
                &next,
                &format!("round {}: {} angle(s) planned", cp.round, n),
            )
        }

        // ── search: ONE sonar call, and the checkpoint straight after it ───
        ResearchStage::Search => {
            let Some(query) = cp.plan.get(cp.done as usize).cloned() else {
                // The round is finished. Defensive rather than reachable — the
                // branch below advances the round as it consumes the last
                // query — but a checkpoint written by an older deploy could
                // land here.
                let mut next = cp.clone();
                next.stage = ResearchStage::Plan;
                next.round = cp.round + 1;
                next.plan = Vec::new();
                next.done = 0;
                return step_next(&next, &format!("round {} complete", cp.round));
            };
            let n = cp.queries_run + 1;
            (ctx.log)(format!("searching ({n}): {}", truncate_chars(&query, 80)));
            let mut registry = SourceRegistry::from(&cp.sources);
            let note;
            let mut failed = cp.search_failed;
            let hit = async {
                stop_if_abandoned(ctx)?;
                match tokio::time::timeout(
                    SEARCH_CALL_BUDGET,
                    (deps.search)(SearchArgs {
                        run_id: run_id.clone(),
                        model: cp.search_model.clone(),
                        supplier: cp.search_supplier.clone(),
                        query: query.clone(),
                    }),
                )
                .await
                {
                    Ok(hit) => hit.map(Some),
                    // THE BUDGET, not the driver's deadline: the call is
                    // dropped here, inside the step, so the step still
                    // returns and checkpoints. (The request already on the
                    // wire finishes on its own and is billed — that cost is
                    // the supplier's latency, and this is the cheaper of the
                    // two ways to pay it.)
                    Err(_) => Ok(None),
                }
            }
            .await;
            let hit = match hit {
                Ok(Some(hit)) => Ok(hit),
                Ok(None) if cp.search_timeouts < MAX_SEARCH_TIMEOUTS => {
                    // Asked again from THIS cursor on the next step — a
                    // retry the run survives, counted so it cannot loop.
                    let mut next = cp.clone();
                    next.search_timeouts = cp.search_timeouts + 1;
                    return step_next(
                        &next,
                        &format!(
                            "search ({n}) ran past its budget — asking again ({} of {})",
                            next.search_timeouts, MAX_SEARCH_TIMEOUTS
                        ),
                    );
                }
                Ok(None) => Err(format!(
                    "the search ran past its {}s budget {} times",
                    SEARCH_CALL_BUDGET.as_secs(),
                    MAX_SEARCH_TIMEOUTS + 1
                )),
                Err(e) => Err(e),
            };
            match hit {
                Ok(hit) => {
                    note = format!(
                        "### Query: {}\n{}",
                        query,
                        registry.renumber(&hit.content, &hit.sources)
                    );
                }
                Err(e) => {
                    // ONE DEAD QUERY COSTS ONE ANGLE, unchanged — except that
                    // an abandoned step must not be recorded as a failed
                    // search: it is this driver being taken off the run, and
                    // the query has not been asked yet.
                    if ctx.signal.is_aborted() {
                        return Err(e);
                    }
                    failed = true;
                    note = format!("### Query: {}\n(search failed: {e})", query);
                }
            }
            let done = cp.done + 1;
            let round_over = done >= cp.plan.len() as u64;
            let mut next = cp.clone();
            // The round advances IN THE SAME WRITE that records its last
            // query, so there is no checkpoint in which a completed round is
            // still pointing at a query that has already run.
            if round_over {
                next.stage = ResearchStage::Plan;
                next.round = cp.round + 1;
                next.plan = Vec::new();
                next.done = 0;
            } else {
                next.done = done;
            }
            next.queries_run = n;
            next.findings.push(note);
            next.sources = registry.list();
            next.search_failed = failed;
            next.search_timeouts = 0;
            // IS THAT ENOUGH? Asked at a round boundary only, and only with a
            // round still left to spend: on the last round there is nothing to
            // save, and a run with nothing citable yet has no findings for the
            // question to read. An abandoned step is not asked either — the
            // search above is already paid for, and checkpointing it the
            // ordinary way is worth more than the question.
            if round_over
                && next.round <= cp.rounds
                && !next.sources.is_empty()
                && !ctx.signal.is_aborted()
                && (deps.enough)(EnoughArgs {
                    run_id: run_id.clone(),
                    question: input.question.clone(),
                    scope_read: cp.scope_read.clone(),
                    findings: next.findings.clone(),
                    round: cp.round,
                    rounds: cp.rounds,
                    mode: input.mode,
                })
                .await
            {
                // The remaining rounds go unspent, and the phase says why: a
                // run that simply stopped planning would read as a budget
                // somebody had miscounted.
                next.stage = ResearchStage::Synthesize;
                return step_next(&next, &format!("enough after round {}", cp.round));
            }
            step_next(&next, &format!("searched {n}"))
        }

        // ── synthesize: ONE persona call ───────────────────────────────────
        ResearchStage::Synthesize => {
            if cp.sources.is_empty() {
                // NOTHING CITABLE, AND NOBODY IS ASKED. This used to park on a
                // human decision — "search again?" — on the theory that only
                // the person who asked can tell a transient search outage from
                // a question the web cannot answer. Two runs parked on
                // 2026-08-28 and sat for hours looking exactly like working
                // ones (ticket #5): research is an autonomous harness. The
                // transient case answers ITSELF on the retry below, and the
                // unanswerable case was never going to be rescued by a human
                // clicking "search again" either — it ends the run, loudly,
                // with a sentence in `error`.
                if cp.retries >= MAX_NO_SOURCE_RETRIES {
                    return Err(NO_SOURCES.into());
                }
                let (stage, plan) = first_round(input);
                let mut next = cp.clone();
                next.stage = stage;
                next.plan = plan;
                // The findings are dropped with the round: with no sources in
                // the registry every one of them is a failure note or uncited
                // prose, and carrying them into the retry would put them in
                // the report.
                next.round = 1;
                next.done = 0;
                next.findings = Vec::new();
                next.search_failed = false;
                next.retries = cp.retries + 1;
                return step_next(&next, "searching again");
            }

            (ctx.log)("writing the report".to_string());
            stop_if_abandoned(ctx)?;
            // ONE REGISTRY FOR THE WHOLE STEP, and it is the capped one: the
            // source list handed to the writer, the markers that are allowed
            // to resolve, and the Sources section underneath the prose all
            // have to agree about which [n] exist, or the report would cite a
            // number its own list does not carry.
            let cap = if cp.max_sources == 0 {
                0
            } else {
                cp.max_sources + cp.seeded_sources
            };
            let registry = SourceRegistry::from(&capped(&cp.sources, cap));
            let synth_sources: Vec<SynthSource> = registry
                .list()
                .iter()
                .map(|s| SynthSource {
                    idx: s.idx,
                    url: s.url.clone(),
                    title: s.title.clone(),
                })
                .collect();
            let SynthOutcome { doc, ungrounded } = (deps.synthesize)(SynthesizeArgs {
                run_id: run_id.clone(),
                agent_model: input.agent_model.clone(),
                question: input.question.clone(),
                mode: input.mode,
                sources: synth_sources,
                findings: cp.findings.clone(),
                search_failed: cp.search_failed,
            })
            .await?;

            // Keep only markers that resolve; append the mechanical Sources
            // section.
            //
            // `dropped` is counted rather than only stripped. Deleting an
            // invented citation is the right thing to save, but it also made a
            // model that fabricates half its markers look identical to one
            // that cites perfectly — the exact model-fitness signal this run
            // is in the best position to report, thrown away by the line that
            // fixed the symptom.
            let known: HashSet<u64> = registry.list().iter().map(|s| s.idx).collect();
            // `dropped` counts INVENTED markers — numbers no source the run
            // read ever carried. A marker the cap took off the report's list
            // was a real citation the writer saw in the findings, and
            // counting it as fabricated would make a capped run read as a
            // model that makes things up.
            let read: HashSet<u64> = cp.sources.iter().map(|s| s.idx).collect();
            let dropped = marker_nums(&doc)
                .into_iter()
                .filter(|n| !read.contains(n))
                .count() as u64;
            let cleaned = cleanup_markers(&doc, &known);
            let cited: HashSet<u64> = marker_nums(&cleaned).into_iter().collect();
            let sources_md = registry
                .list()
                .iter()
                .map(|s| {
                    format!(
                        "{}. [{}]({}){}",
                        s.idx,
                        s.title.clone().unwrap_or_else(|| s.url.clone()),
                        s.url,
                        if cited.contains(&s.idx) {
                            ""
                        } else {
                            " *(consulted)*"
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let mut next = cp.clone();
            next.stage = ResearchStage::Artifact;
            next.report = Some(Report {
                title: title_of(&cleaned, &input.question),
                body: format!("{cleaned}\n\n## Sources\n\n{sources_md}\n"),
                cited: cited.len() as u64,
                dropped,
                ungrounded,
            });
            step_next(&next, "filing the report")
        }

        // ── artifact: get an addressable id BEFORE anything writes a body ──
        ResearchStage::Artifact => {
            let Some(report) = cp.report.clone() else {
                let mut next = cp.clone();
                next.stage = ResearchStage::Synthesize;
                return step_next(&next, "writing the report");
            };
            // THE GUARD AGAINST TWO REPORTS. The checkpoint first (the
            // ordinary resume), then the LINK — which is written in the same
            // breath as the create, so an entry whose predecessor died after
            // creating but before checkpointing still finds the artifact it
            // made instead of making another one.
            let existing = match cp.artifact_id.clone() {
                Some(id) => Some(id),
                None => (deps.linked_artifact)(run_id.clone()).await?,
            };
            if let Some(existing) = existing {
                let mut next = cp.clone();
                next.artifact_id = Some(existing);
                next.stage = ResearchStage::Save;
                return step_next(&next, "saving the report");
            }
            stop_if_abandoned(ctx)?;
            let artifact_id = (deps.create_report)(CreateReportArgs {
                run_id: run_id.clone(),
                title: report.title,
                owner_user_id: input.owner_user_id.clone(),
                requested_by: input.requested_by.clone(),
                agent_label: (deps.agent_label)(&input.agent_model),
            })
            .await?;
            let mut next = cp.clone();
            next.artifact_id = Some(artifact_id);
            next.stage = ResearchStage::Save;
            step_next(&next, "saving the report")
        }

        // ── save: four writes, every one of them keyed ─────────────────────
        ResearchStage::Save => {
            let (Some(report), Some(artifact_id)) = (cp.report.clone(), cp.artifact_id.clone())
            else {
                let mut next = cp.clone();
                next.stage = if cp.report.is_some() {
                    ResearchStage::Artifact
                } else {
                    ResearchStage::Synthesize
                };
                return step_next(&next, "filing the report");
            };
            stop_if_abandoned(ctx)?;
            // Org-ness from the row, not from the owner: an org-agent run
            // publishes org-wide even though the ladder stamps the human it
            // answers as the run's owner.
            let org_run = (deps.org_run)(run_id.clone()).await?;
            let member_ids = if input.owner_user_id.is_some() && !org_run {
                (deps.member_ids)(run_id.clone()).await?
            } else {
                Vec::new()
            };
            (deps.write_report)(WriteReportArgs {
                artifact_id: artifact_id.clone(),
                body: report.body.clone(),
                owner_user_id: input.owner_user_id.clone(),
                org_run,
                agent_label: (deps.agent_label)(&input.agent_model),
                agent_model: input.agent_model.clone(),
                member_ids,
            })
            .await?;
            (deps.save_sources)(run_id.clone(), cp.sources.clone()).await?;
            (deps.finish_row)(FinishRowArgs {
                run_id: run_id.clone(),
                artifact_id: artifact_id.clone(),
                stats: json!({
                    "queries": cp.queries_run,
                    "sources": cp.sources.len(),
                    "cited": report.cited,
                    "dropped": report.dropped,
                    "ungrounded": report.ungrounded,
                }),
            })
            .await?;
            let mut next = cp.clone();
            next.stage = ResearchStage::Publish;
            step_next(&next, "publishing")
        }

        // ── publish: the last step, and deliberately the smallest ──────────
        ResearchStage::Publish => {
            let (Some(report), Some(artifact_id)) = (cp.report.clone(), cp.artifact_id.clone())
            else {
                return Ok(StepResult::Done {
                    result: json!({
                        "artifactId": cp.artifact_id,
                        "sources": cp.sources.len(),
                    }),
                });
            };
            stop_if_abandoned(ctx)?;
            // Indexing first because it is keyed on (sourceType, sourceId) and
            // hashes its content: a repeat is a no-op. The BELL is not keyed,
            // so it goes last and nothing follows it but the terminal write.
            // Org-ness re-derived here, not carried on the checkpoint — the
            // answer rides no serialized state, so a run resumed across a
            // deploy resolves it the way the start would now.
            let org_run = (deps.org_run)(run_id.clone()).await?;
            (deps.index)(IndexArgs {
                run_id: run_id.clone(),
                artifact_id: artifact_id.clone(),
                title: report.title.clone(),
                body: report.body.clone(),
                question: input.question.clone(),
                mode: input.mode,
                owner_user_id: input.owner_user_id.clone(),
                org_run,
            })
            .await?;
            if let Some(owner) = &input.owner_user_id
                && let Err(e) = (deps.notify)(NotifyArgs {
                    owner_user_id: owner.clone(),
                    run_id: run_id.clone(),
                    title: report.title.clone(),
                    agent_label: (deps.agent_label)(&input.agent_model),
                    mode: input.mode,
                    sources: cp.sources.len() as u64,
                })
                .await
            {
                tracing::error!(
                    "[runs/research] {run_id}: the report is saved but the notification failed: {e}"
                );
            }
            // THE FINISH ANNOUNCEMENT, into the discussion the run has been
            // talking in. No model call — publish stays free — and the marker
            // keeps a crash between the bell and the terminal write from
            // ringing twice. A failed post never fails the run: the report is
            // saved, indexed and notified, and the chat is the newest of those
            // four courtesies, not the load-bearing one.
            if let Err(e) = (deps.post_to_conversation)(PostTurnArgs {
                run_id: run_id.clone(),
                marker: format!("{run_id}:report-ready"),
                body: format!(
                    "Report ready: **{}** — {} sources ({} cited). [Open it beside this discussion](/research/{run_id}).",
                    report.title,
                    cp.sources.len(),
                    report.cited
                ),
            })
            .await
            {
                tracing::error!(
                    "[runs/research] {run_id}: the report is saved but the discussion was not told: {e}"
                );
            }
            Ok(StepResult::Done {
                result: json!({
                    "artifactId": artifact_id,
                    "sources": cp.sources.len(),
                    "queries": cp.queries_run,
                }),
            })
        }
    }
}

async fn mirror_failure(ctx: &RunStepContext, deps: &ResearchRunDeps, message: &str) {
    if ctx.signal.is_aborted() {
        return;
    }
    if let Err(write) = (deps.fail_row)(ctx.run.id.clone(), message.to_string()).await {
        tracing::error!(
            "[runs/research] {}: could not record \"{message}\" on the research row: {write}",
            ctx.run.id
        );
    }
}

async fn research_step(ctx: RunStepContext, deps: &ResearchRunDeps) -> Result<StepResult, String> {
    let input: ResearchInput =
        serde_json::from_value(ctx.input.clone()).map_err(|e| format!("research input: {e}"))?;
    // begin runs when there is no checkpoint at all.
    if ctx.checkpoint.is_null() {
        return begin(&ctx, deps, &input).await;
    }
    let cp: ResearchCheckpoint = serde_json::from_value(ctx.checkpoint.clone())
        .map_err(|e| format!("research checkpoint: {e}"))?;
    match advance(&ctx, deps, &input, &cp).await {
        Ok(r) => Ok(r),
        Err(e) => {
            mirror_failure(&ctx, deps, &e).await;
            Err(e)
        }
    }
}

/// The dials a run actually works at: the caller's when they named any, the
/// mode's preset otherwise. Out-of-band dials fall back to the preset rather
/// than failing the run — the route validates and names the field, and an
/// input that reaches a driver anyway (a row an older deploy wrote, a
/// hand-made enqueue) is not worth ending a paid run over.
fn effective_dials(input: &ResearchInput) -> Dials {
    input
        .dials
        .and_then(|d| d.validate().ok())
        .unwrap_or_else(|| Dials::from_mode(input.mode))
}

async fn begin(
    ctx: &RunStepContext,
    deps: &ResearchRunDeps,
    input: &ResearchInput,
) -> Result<StepResult, String> {
    let result = async {
        (deps.ensure_row)(&ctx.run.id, input.clone()).await?;
        let Some(plan) = (deps.search_plan_for)(input.mode).await else {
            // The same refusal `start_research` makes up front, restated here
            // because a reclaimed run is entered without going through it —
            // and a gateway that lost its only proven search path between the
            // click and the resume is a real state.
            return Err(NO_SEARCH_REASON.to_string());
        };
        let search_model = plan.model.clone();
        // THE DIALS FIRST, THEN THE CLAMP: the dials are what the caller asked
        // for, and `adapt_budget` is what the search model that was actually
        // resolved can usefully be asked to do.
        let dials = effective_dials(input);
        let budget = adapt_budget(budget_for_dials(input.mode, dials), &search_model);
        // A FOLLOW-UP CONTINUES ITS PARENT'S NUMBERING. Seeded here, into the
        // checkpoint, so [1]..[n] keep meaning what the parent's
        // already-written prose says they mean and anything new starts above
        // the highest — and so that a reclaim rebuilds the same registry
        // rather than restarting at [1] and silently re-aiming every citation
        // a human already read.
        let parent_sources = match &input.parent_run_id {
            Some(pid) => (deps.sources_of)(pid.clone()).await?,
            None => Vec::new(),
        };
        let (stage, plan_round) = first_round(input);
        // THE SCOPE STEP HAPPENS ONLY HERE. `first_round` keeps answering
        // Plan for briefs and expeditions because the synthesize no-sources
        // RETRY also asks it — and a retry that re-scoped would put clarifying
        // questions under a run that already has findings, re-asking a person
        // who already answered. The upgrade is begin's alone.
        let stage = if matches!(stage, ResearchStage::Plan) {
            ResearchStage::Scope
        } else {
            stage
        };
        let checkpoint = ResearchCheckpoint {
            stage,
            search_model,
            search_supplier: plan.supplier,
            rounds: budget.rounds,
            per_round: budget.queries,
            max_sources: dials.max_sources(),
            seeded_sources: parent_sources.len() as u64,
            round: 1,
            done: 0,
            queries_run: 0,
            plan: plan_round,
            findings: Vec::new(),
            sources: parent_sources,
            search_failed: false,
            retries: 0,
            search_timeouts: 0,
            scope_read: None,
            scope_answer: None,
            report: None,
            artifact_id: None,
        };
        step_next(&checkpoint, "starting")
    }
    .await;
    match result {
        Ok(r) => Ok(r),
        Err(e) => {
            mirror_failure(ctx, deps, &e).await;
            Err(e)
        }
    }
}

/// The real step deps. They need the AppState, which the boot wiring owns, so
/// they are installed separately from registration; an unarmed step is
/// the loud refusal below — reached only by a driver armed before its deps,
/// which is a wiring bug.
static ARMED_DEPS: OnceLock<ResearchRunDeps> = OnceLock::new();

pub fn arm_research_step(deps: ResearchRunDeps) {
    let _ = ARMED_DEPS.set(deps);
}

/// The registered definition, exactly once per process — registered on the
/// first call, which `start_research`
/// makes before any enqueue, so the row's kind is always registered before it
/// is written. The returned `&'static Arc` is the same one the registry holds.
pub fn research_run() -> &'static Arc<RunDefinition> {
    static DEF: OnceLock<Arc<RunDefinition>> = OnceLock::new();
    DEF.get_or_init(|| {
        register_run(RunDefinition {
            kind: RESEARCH_RUN_KIND.into(),
            label: "Research".into(),
            step: Arc::new(|ctx| {
                Box::pin(async move {
                    let Some(deps) = ARMED_DEPS.get().cloned() else {
                        return Err(
                            "research steps are armed by the scheduler's boot wiring; this \
                             step was reached by a driver armed before its deps were"
                                .into(),
                        );
                    };
                    research_step(ctx, &deps).await
                })
            }),
            audience: Arc::new(audience),
            // ONE STAGE'S BUDGET, and it has to be bigger than the transport's
            // worst case rather than a guess at the typical one: a step that
            // blows this is filed as an error and NOT retried (the step is
            // probably still running, and re-entering would put two copies in
            // flight). The ceiling underneath it is the gateway's own timeout,
            // ten minutes, and a search against a deep-research-class model
            // genuinely takes minutes.
            //
            // THE PRICE, stated: this is also the lease TTL, so a research run
            // whose driver was killed mid-step is reclaimable about eleven
            // minutes later (plus one 30s sweep). That is the cost of never
            // abandoning a step that might still be spending — measured
            // against the behavior it replaces, which was to wait forty-five
            // minutes and then mark the run failed.
            max_step_ms: 11 * 60_000,
            idle_step_ms: None,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
        })
    })
}

#[cfg(test)]
mod tests {
    use talaria_runs_define::{Authority, RunRow};
    // What a research run is worth is what it keeps when the process dies, so
    // that is what this file measures: every test below kills a driver
    // somewhere and then asks what the resumed run PAID for and what it
    // PRODUCED.
    //
    // THE DRIVER IS SIMULATED, not mocked. `research_step` is the definition's
    // whole contract with runs/run.rs, and the two rules that make an
    // assertion here mean anything are the two the real driver follows: a
    // `next` result's checkpoint is what the NEXT entry is given, and `killAt`
    // drops one on the floor — exactly what a crash between the step and the
    // checkpoint write does, and how the at-least-once cost is
    // stated as a number rather than as a paragraph.
    use super::*;
    use talaria_runs_define::{DecisionAnswer, RunState, StepSignal};

    // ── The fake world ──────────────────────────────────────────────────────

    #[derive(Default)]
    struct World {
        searched: Vec<String>,
        suppliers: Vec<Option<Supplier>>,
        scoped: u32,
        /// Every early-exit ask, as (the round that finished, the allowance).
        /// A list rather than a count because WHEN the question was asked is
        /// the whole of the contract.
        enough_asks: Vec<(u64, u64)>,
        posted: Vec<(String, String)>,
        planned_notes: Vec<Option<String>>,
        planned: u32,
        synthesized: u32,
        created: Vec<String>,
        written: Vec<(String, String)>,
        report_org: Vec<bool>,
        member_fetches: u32,
        org_answer: bool,
        indexed: u32,
        notified: u32,
        finished: Vec<(String, Value)>,
        failed: Vec<String>,
        sources_saved: Vec<Vec<ResearchSource>>,
        parent_sources: Vec<ResearchSource>,
        link: Option<String>,
        row_exists: bool,
        conversation: Option<String>,
        posted_markers: HashSet<String>,
        dead_queries: HashSet<String>,
        all_searches_dead: bool,
        revive_after: Option<u32>,
        artifact_seq: u32,
    }

    /// The per-test overrides, so the world fake itself stays one thing.
    struct WorldSpec {
        plan_model: &'static str,
        plan_supplier: Option<Supplier>,
        empty_plan: bool,
        synthesize_error: Option<String>,
        org_run: bool,
        abort_tx: Option<tokio::sync::watch::Sender<bool>>,
        scope_vague: bool,
        scope_none: bool,
        has_conversation: bool,
        /// What the early-exit judgment answers. False is the default because
        /// false is what an install with no decision model configured gets.
        enough_true: bool,
    }

    impl Default for WorldSpec {
        fn default() -> Self {
            WorldSpec {
                plan_model: "sonar-pro",
                plan_supplier: None,
                empty_plan: false,
                synthesize_error: None,
                org_run: false,
                abort_tx: None,
                scope_vague: false,
                scope_none: false,
                has_conversation: true,
                enough_true: false,
            }
        }
    }

    fn make_world(spec: WorldSpec) -> (Arc<std::sync::Mutex<World>>, ResearchRunDeps) {
        let WorldSpec {
            plan_model,
            plan_supplier,
            empty_plan,
            synthesize_error,
            org_run,
            abort_tx,
            scope_vague,
            scope_none,
            has_conversation,
            enough_true,
        } = spec;
        let w: Arc<std::sync::Mutex<World>> = Arc::new(std::sync::Mutex::new(World {
            row_exists: true,
            org_answer: org_run,
            conversation: has_conversation.then(|| "conv-1".to_string()),
            ..Default::default()
        }));

        let deps = ResearchRunDeps {
            search_plan_for: Arc::new(move |_mode| {
                let plan = SearchPlan {
                    model: plan_model.to_string(),
                    via: if plan_supplier.is_some() {
                        SearchVia::Tool
                    } else {
                        SearchVia::Native
                    },
                    supplier: plan_supplier.clone(),
                };
                Box::pin(async move { Some(plan) })
            }),
            scope_ask: {
                let w = w.clone();
                Arc::new(move |_args: ScopeArgs| {
                    let w = w.clone();
                    Box::pin(async move {
                        let mut g = w.lock().expect("the world is never held across an await");
                        g.scoped += 1;
                        if scope_none {
                            return None;
                        }
                        Some(ScopeVerdict {
                            crisp: !scope_vague,
                            read: "I read the ask as: postgres 17 replication changes.".into(),
                            questions: if scope_vague {
                                vec![
                                    "Which postgres major version matters here?".into(),
                                    "Is failover the behavior you care about, or slot state?"
                                        .into(),
                                ]
                            } else {
                                Vec::new()
                            },
                        })
                    })
                })
            },
            enough: {
                let w = w.clone();
                Arc::new(move |args: EnoughArgs| {
                    let w = w.clone();
                    Box::pin(async move {
                        w.lock()
                            .expect("the world is never held across an await")
                            .enough_asks
                            .push((args.round, args.rounds));
                        enough_true
                    })
                })
            },
            plan_queries: {
                let w = w.clone();
                Arc::new(move |args: PlanQueriesArgs| {
                    let w = w.clone();
                    Box::pin(async move {
                        let mut g = w.lock().expect("the world is never held across an await");
                        g.planned += 1;
                        g.planned_notes.push(args.scope_note);
                        if empty_plan {
                            return Vec::new();
                        }
                        (0..args.max)
                            .map(|i| format!("angle {}.{}", g.planned, i + 1))
                            .collect()
                    })
                })
            },
            search: {
                let w = w.clone();
                Arc::new(move |args: SearchArgs| {
                    let w = w.clone();
                    let abort_tx = abort_tx.clone();
                    Box::pin(async move {
                        let mut g = w.lock().expect("the world is never held across an await");
                        g.searched.push(args.query.clone());
                        g.suppliers.push(args.supplier.clone());
                        if let Some(tx) = &abort_tx {
                            let _ = tx.send(true);
                            return Err("aborted".into());
                        }
                        // `revive_after`: a transient outage — dead for the
                        // first N searches of the run, healthy from the next
                        // one on. What the retry has to survive.
                        let n = g.searched.len() as u32;
                        let dead = g.all_searches_dead && g.revive_after.is_none_or(|r| n <= r);
                        if dead || g.dead_queries.contains(&args.query) {
                            return Err(format!("search stage 502 on \"{}\"", args.query));
                        }
                        Ok(SearchHit {
                            content: format!("findings for {} [1]", args.query),
                            sources: vec![SourceSeed {
                                url: format!("https://example.com/{}", args.query),
                                title: Some(args.query.clone()),
                                snippet: Some("s".into()),
                            }],
                        })
                    })
                })
            },
            synthesize: {
                let w = w.clone();
                Arc::new(move |_args: SynthesizeArgs| {
                    let w = w.clone();
                    let err = synthesize_error.clone();
                    Box::pin(async move {
                        let mut g = w.lock().expect("the world is never held across an await");
                        g.synthesized += 1;
                        if let Some(e) = err {
                            return Err(e);
                        }
                        Ok(SynthOutcome {
                            doc: "# A report\n\nthe vendor published a SOC 2 Type II [1]".into(),
                            ungrounded: 0,
                        })
                    })
                })
            },
            agent_label: Arc::new(|m: &str| m.to_string()),
            ensure_row: {
                let w = w.clone();
                Arc::new(move |_run_id: &str, _input: ResearchInput| {
                    let w = w.clone();
                    Box::pin(async move {
                        w.lock()
                            .expect("the world is never held across an await")
                            .row_exists = true;
                        Ok(())
                    })
                })
            },
            sources_of: {
                let w = w.clone();
                Arc::new(move |_run_id: String| {
                    let w = w.clone();
                    Box::pin(async move {
                        Ok(w.lock()
                            .expect("the world is never held across an await")
                            .parent_sources
                            .clone())
                    })
                })
            },
            row_exists: {
                let w = w.clone();
                Arc::new(move |_run_id: String| {
                    let w = w.clone();
                    Box::pin(async move {
                        Ok(w.lock()
                            .expect("the world is never held across an await")
                            .row_exists)
                    })
                })
            },
            member_ids: {
                let w = w.clone();
                Arc::new(move |_run_id: String| {
                    let w = w.clone();
                    Box::pin(async move {
                        w.lock()
                            .expect("the world is never held across an await")
                            .member_fetches += 1;
                        Ok(vec!["member-1".to_string()])
                    })
                })
            },
            org_run: {
                let w = w.clone();
                Arc::new(move |_run_id: String| {
                    let w = w.clone();
                    Box::pin(async move {
                        Ok(w.lock()
                            .expect("the world is never held across an await")
                            .org_answer)
                    })
                })
            },
            save_sources: {
                let w = w.clone();
                Arc::new(move |_run_id: String, sources: Vec<ResearchSource>| {
                    let w = w.clone();
                    Box::pin(async move {
                        w.lock()
                            .expect("the world is never held across an await")
                            .sources_saved
                            .push(sources);
                        Ok(())
                    })
                })
            },
            finish_row: {
                let w = w.clone();
                Arc::new(move |args: FinishRowArgs| {
                    let w = w.clone();
                    Box::pin(async move {
                        w.lock()
                            .expect("the world is never held across an await")
                            .finished
                            .push((args.artifact_id, args.stats));
                        Ok(())
                    })
                })
            },
            fail_row: {
                let w = w.clone();
                Arc::new(move |_run_id: String, error: String| {
                    let w = w.clone();
                    Box::pin(async move {
                        w.lock()
                            .expect("the world is never held across an await")
                            .failed
                            .push(error);
                        Ok(())
                    })
                })
            },
            linked_artifact: {
                let w = w.clone();
                Arc::new(move |_run_id: String| {
                    let w = w.clone();
                    Box::pin(async move {
                        Ok(w.lock()
                            .expect("the world is never held across an await")
                            .link
                            .clone())
                    })
                })
            },
            create_report: {
                let w = w.clone();
                Arc::new(move |_args: CreateReportArgs| {
                    let w = w.clone();
                    Box::pin(async move {
                        let mut g = w.lock().expect("the world is never held across an await");
                        g.artifact_seq += 1;
                        let id = format!("art-{}", g.artifact_seq);
                        g.created.push(id.clone());
                        // The real `create_report` links in the same breath as
                        // it creates, which is what makes the id addressable by
                        // the next entry. The fake does the same, or the "two
                        // artifacts" test would be testing the fake.
                        g.link = Some(id.clone());
                        Ok(id)
                    })
                })
            },
            write_report: {
                let w = w.clone();
                Arc::new(move |args: WriteReportArgs| {
                    let w = w.clone();
                    Box::pin(async move {
                        let mut g = w.lock().expect("the world is never held across an await");
                        g.written.push((args.artifact_id, args.body));
                        g.report_org.push(args.org_run);
                        Ok(())
                    })
                })
            },
            index: {
                let w = w.clone();
                Arc::new(move |_args: IndexArgs| {
                    let w = w.clone();
                    Box::pin(async move {
                        w.lock()
                            .expect("the world is never held across an await")
                            .indexed += 1;
                        Ok(())
                    })
                })
            },
            notify: {
                let w = w.clone();
                Arc::new(move |_args: NotifyArgs| {
                    let w = w.clone();
                    Box::pin(async move {
                        w.lock()
                            .expect("the world is never held across an await")
                            .notified += 1;
                        Ok(())
                    })
                })
            },
            conversation_of: {
                let w = w.clone();
                Arc::new(move |_run_id: String| {
                    let w = w.clone();
                    Box::pin(async move {
                        Ok(w.lock()
                            .expect("the world is never held across an await")
                            .conversation
                            .clone())
                    })
                })
            },
            post_to_conversation: {
                let w = w.clone();
                Arc::new(move |args: PostTurnArgs| {
                    let w = w.clone();
                    Box::pin(async move {
                        let mut g = w.lock().expect("the world is never held across an await");
                        if g.conversation.is_none() {
                            return Ok(());
                        }
                        // Idempotent on the marker, exactly like the real
                        // post_agent_turn — the re-entry tests below depend on
                        // the FAKE holding the same contract as the edge it
                        // stands in for.
                        if g.posted_markers.insert(args.marker.clone()) {
                            g.posted.push((args.marker, args.body));
                        }
                        Ok(())
                    })
                })
            },
        };
        (w, deps)
    }

    fn input(mode: ResearchDepth) -> ResearchInput {
        ResearchInput {
            question: "what changed in postgres 17".into(),
            mode,
            agent_model: "nomad".into(),
            owner_user_id: Some("user-1".into()),
            requested_by: "user-1".into(),
            parent_run_id: None,
            dials: None,
            conversation_id: None,
        }
    }

    /// The same run with the effort dial on its middle notch and one angle a
    /// round: two rounds, one search each, so a step count stays readable.
    fn two_round(mode: ResearchDepth) -> ResearchInput {
        ResearchInput {
            dials: Some(Dials {
                effort: 2,
                breadth: 1,
                sources: 3,
            }),
            ..input(mode)
        }
    }

    fn source(idx: u64) -> ResearchSource {
        ResearchSource {
            idx,
            url: format!("https://example.com/{idx}"),
            title: None,
            snippet: None,
        }
    }

    fn row_for(input: &ResearchInput) -> RunRow {
        RunRow {
            id: "run-1".into(),
            kind: RESEARCH_RUN_KIND.into(),
            owner_user_id: input.owner_user_id.clone(),
            subject_type: Some("research".into()),
            subject_id: Some("run-1".into()),
            state: RunState::Running,
            phase: "queued".into(),
            checkpoint: Value::Null,
            input: serde_json::to_value(input).expect("the test input serializes"),
            result: Value::Null,
            error: None,
            attempt: 0,
            crashes: 0,
            lease_owner: Some("token".into()),
            lease_expires_at: None,
            approval_key: None,
            decision: None,
            created_at: "2026-08-06T00:00:00.000Z".into(),
            updated_at: "2026-08-06T00:00:00.000Z".into(),
            started_at: Some("2026-08-06T00:00:00.000Z".into()),
            finished_at: Some("2026-08-06T00:00:00.000Z".into()),
        }
    }

    struct DriveOutcome {
        steps: u32,
        result: Option<Value>,
        error: Option<String>,
        parked: Option<DecisionRequest>,
    }

    async fn drive_run_with(
        deps: &ResearchRunDeps,
        input: &ResearchInput,
        kill_at: Option<u32>,
        answer: Option<DecisionAnswer>,
    ) -> DriveOutcome {
        let mut checkpoint: Value = Value::Null;
        let mut attempt: i32 = 0;
        let mut steps: u32 = 0;
        // The answer the test wants delivered, and whether this entry carries
        // it: the driver only sets `decision` once the row is parked awaiting
        // — never on the way in — so the fake delivers exactly one entry
        // after the park is seen, and never before.
        let mut supply = answer;
        let mut deliver: Option<DecisionAnswer> = None;
        let log: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|_| ());
        loop {
            assert!(
                steps < 200,
                "the run did not stop after 200 steps — the budget does not bound the loop"
            );
            steps += 1;
            let mut row = row_for(input);
            row.attempt = attempt;
            let ctx = RunStepContext {
                activity: talaria_runs_define::StepActivity::new(),
                run: row,
                input: serde_json::to_value(input).expect("the test input serializes"),
                checkpoint: checkpoint.clone(),
                decision: deliver.take(),
                signal: StepSignal::channel().1,
                log: log.clone(),
                attempt,
            };
            match research_step(ctx, deps).await {
                Err(e) => {
                    return DriveOutcome {
                        steps,
                        result: None,
                        error: Some(e),
                        parked: None,
                    };
                }
                Ok(StepResult::Done { result }) => {
                    return DriveOutcome {
                        steps,
                        result: Some(result),
                        error: None,
                        parked: None,
                    };
                }
                Ok(StepResult::Next { checkpoint: cp, .. }) => {
                    if kill_at == Some(steps) {
                        // THE CRASH. The checkpoint never landed, so the next
                        // driver re-enters with the one before it — and
                        // `attempt` moves, which is the only thing that tells
                        // the step it has been here before.
                        attempt += 1;
                    } else {
                        checkpoint = cp;
                    }
                }
                // The park. The driver persists it and waits; the fake spends
                // its answer on the next entry, the way a person's decide()
                // arrives one step after the question.
                Ok(StepResult::Decide { question }) => match supply.take() {
                    Some(a) => {
                        assert_eq!(a.key, question.key, "the answer must answer the park");
                        deliver = Some(a);
                    }
                    None => {
                        return DriveOutcome {
                            steps,
                            result: None,
                            error: None,
                            parked: Some(question),
                        };
                    }
                },
                other => panic!("research does not defer: {other:?}"),
            }
        }
    }

    async fn drive_run(
        deps: &ResearchRunDeps,
        input: &ResearchInput,
        kill_at: Option<u32>,
    ) -> DriveOutcome {
        drive_run_with(deps, input, kill_at, None).await
    }

    fn stats_sources(g: &World) -> u64 {
        g.finished[0].1["sources"]
            .as_u64()
            .expect("sources is a number")
    }

    // ── The budgets still bound the loop ────────────────────────────────────

    #[tokio::test]
    async fn recon_asks_the_question_itself_one_search_no_planner_call() {
        let (w, deps) = make_world(WorldSpec::default());
        let out = drive_run(&deps, &input(ResearchDepth::Recon), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.planned, 0);
        assert_eq!(g.searched, ["what changed in postgres 17"]);
    }

    #[tokio::test]
    async fn brief_plans_once_and_runs_three_queries() {
        let (w, deps) = make_world(WorldSpec::default());
        let out = drive_run(&deps, &input(ResearchDepth::Brief), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.planned, 1);
        assert_eq!(g.searched.len(), 3);
    }

    #[tokio::test]
    async fn expedition_runs_three_rounds_of_four_and_stops_on_its_own() {
        // The expedition preset is the dials at 3/3/3, which is three rounds
        // of four — exactly what the mode cost before it had dials.
        let (w, deps) = make_world(WorldSpec::default());
        let out = drive_run(&deps, &input(ResearchDepth::Expedition), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.planned, 3);
        assert_eq!(g.searched.len(), 12);
        assert_eq!(g.synthesized, 1);
    }

    #[tokio::test]
    async fn a_deep_research_search_model_shrinks_the_loop() {
        let (w, deps) = make_world(WorldSpec {
            plan_model: "perplexity/sonar-deep-research",
            ..Default::default()
        });
        let out = drive_run(&deps, &input(ResearchDepth::Expedition), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        // rounds min(4,2) = 2, one query each.
        assert_eq!(g.planned, 2);
        assert_eq!(g.searched.len(), 2);
    }

    #[tokio::test]
    async fn a_tool_plan_carries_its_supplier_to_every_search_call() {
        // The regression this pins: `plan_search` could say `via: 'tool'` and
        // the run used to throw that half away, posting a bare completion at a
        // model chosen precisely because it CANNOT search. The supplier
        // resolves once at `begin` and rides the checkpoint, so every query of
        // every round takes the same path — including the queries a reclaim
        // re-runs.
        let (w, deps) = make_world(WorldSpec {
            plan_model: "deepseek/deepseek-v4-flash",
            plan_supplier: Some(Supplier {
                server: "talaria".into(),
                tool: "web_search".into(),
            }),
            ..Default::default()
        });
        let out = drive_run(&deps, &input(ResearchDepth::Expedition), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.suppliers.len(), 12);
        assert!(g.suppliers.iter().all(|s| {
            s.as_ref()
                .is_some_and(|s| s.server == "talaria" && s.tool == "web_search")
        }));
    }

    #[tokio::test]
    async fn an_empty_plan_ends_the_round_loop_instead_of_spinning_it() {
        let (w, deps) = make_world(WorldSpec {
            empty_plan: true,
            ..Default::default()
        });
        let out = drive_run(&deps, &input(ResearchDepth::Expedition), None).await;
        // No sources and nothing more to search — the point here is that an
        // empty plan ends the ROUND LOOP instead of spinning it. The run then
        // retries the same empty round its two times (plan → synthesize, three
        // pairs) and ends on the no-sources sentence: 8 steps — one scope plus
        // the three pairs plus begin — not the 2 a straight error would take.
        assert_eq!(out.error.as_deref(), Some(NO_SOURCES));
        assert_eq!(w.lock().unwrap().searched.len(), 0);
        assert_eq!(out.steps, 8);
    }

    // ── The scope step: the run's one conversation with its person ─────────

    #[tokio::test]
    async fn a_crisp_ask_posts_its_read_and_aims_the_plan_at_it() {
        let (w, deps) = make_world(WorldSpec::default()); // the default verdict is crisp
        let out = drive_run(&deps, &input(ResearchDepth::Brief), None).await;
        assert!(out.error.is_none());
        assert!(out.parked.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.scoped, 1);
        // Two turns in the discussion: the read, and (later) the report.
        assert_eq!(g.posted.len(), 2);
        assert_eq!(g.posted[0].0, "run-1:scope");
        assert_eq!(
            g.posted[0].1,
            "I read the ask as: postgres 17 replication changes."
        );
        // The planner was handed the read as the amended ask — a crisp scope
        // still leaves a note, or the questions would be the only path to one.
        assert_eq!(
            g.planned_notes[0].as_deref(),
            Some("I read the ask as: postgres 17 replication changes.")
        );
    }

    #[tokio::test]
    async fn a_vague_ask_parks_in_the_discussion_with_free_text() {
        let (w, deps) = make_world(WorldSpec {
            scope_vague: true,
            ..Default::default()
        });
        let out = drive_run(&deps, &input(ResearchDepth::Brief), None).await;
        // Not an error, not a result: the run is parked on its person.
        assert!(out.error.is_none());
        assert!(out.result.is_none());
        let parked = out.parked.expect("a vague ask parks");
        assert_eq!(parked.key, "scope");
        assert!(
            parked.free_text,
            "the answer is the next sentence in the discussion, not a button"
        );
        // Exactly one option, so decide()'s validation passes — the choice is
        // the sentence, and the href is where a person already in the app
        // would land anyway.
        assert_eq!(parked.options.len(), 1);
        assert_eq!(parked.options[0].id, "answered");
        assert_eq!(parked.href.as_deref(), Some("/research/run-1"));
        let g = w.lock().unwrap();
        // The questions were posted — numbered, with the instruction — and
        // NOTHING WAS SEARCHED: the run refused to commit a guess.
        assert_eq!(g.posted.len(), 1);
        let (marker, body) = &g.posted[0];
        assert_eq!(marker, "run-1:scope");
        assert!(body.contains("1. Which postgres major version matters here?"));
        assert!(body.contains("2. Is failover the behavior you care about, or slot state?"));
        assert!(body.contains("Answer in this discussion and the run starts."));
        assert_eq!(g.searched.len(), 0);
        assert_eq!(g.planned, 0);
        assert_eq!(g.scoped, 1);
    }

    #[tokio::test]
    async fn the_reply_in_the_discussion_folds_into_the_plan() {
        // Vague ask, then the owner answers in chat. The chat plane spends the
        // reply on decide(), the driver re-delivers it here, and the plan is
        // aimed at the answered ask — the whole reason the park exists.
        let (w, deps) = make_world(WorldSpec {
            scope_vague: true,
            ..Default::default()
        });
        let out = drive_run_with(
            &deps,
            &input(ResearchDepth::Brief),
            None,
            Some(DecisionAnswer {
                key: "scope".into(),
                option_id: "answered".into(),
                note: Some("pg 16 → 17, and we care about logical slot failover".into()),
                answered_by: Some("user-1".into()),
                answered_at: "2026-09-02T00:00:00.000Z".into(),
            }),
        )
        .await;
        assert!(out.error.is_none());
        assert!(out.parked.is_none());
        let g = w.lock().unwrap();
        // Questions, then the ack, then the report: three turns, one each.
        assert_eq!(g.posted.len(), 3);
        assert_eq!(g.posted[1].0, "run-1:scope-ack");
        assert_eq!(g.posted[1].1, "Folding that in — starting the run now.");
        // The planner got the answer — the read was posted to the discussion
        // but never checkpointed past the park (a Decide carries no
        // checkpoint), and the raw question is already in the planner's
        // prompt, so the answer is the delta the plan needs.
        assert_eq!(
            g.planned_notes[0].as_deref(),
            Some("The person answered: pg 16 → 17, and we care about logical slot failover")
        );
        assert_eq!(g.scoped, 1, "the answer is not a second scope call");
        assert_eq!(g.searched.len(), 3);
    }

    #[tokio::test]
    async fn re_entry_after_the_park_posts_one_set_of_questions() {
        // The window the marker exists for: the step posted the questions and
        // the park landed, and the re-entry (a reclaim, a re-dispatch) runs
        // the scope call AGAIN — the declared at-least-once cost — while the
        // discussion still sees one turn.
        let (w, deps) = make_world(WorldSpec {
            scope_vague: true,
            ..Default::default()
        });
        let inp = input(ResearchDepth::Brief);
        let first = drive_run(&deps, &inp, None).await;
        assert!(first.parked.is_some());
        let second = drive_run(&deps, &inp, None).await;
        assert!(second.parked.is_some());
        let g = w.lock().unwrap();
        assert_eq!(g.scoped, 2);
        assert_eq!(g.posted.len(), 1, "the marker holds the line to one turn");
        assert_eq!(g.searched.len(), 0);
    }

    #[tokio::test]
    async fn recon_never_scopes() {
        // Recon is the instant mode: the question IS the query. Even a world
        // that would call it vague cannot spend the call.
        let (w, deps) = make_world(WorldSpec {
            scope_vague: true,
            ..Default::default()
        });
        let out = drive_run(&deps, &input(ResearchDepth::Recon), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.scoped, 0);
        // Its only turn is the report-ready one.
        assert_eq!(g.posted.len(), 1);
        assert_eq!(g.posted[0].0, "run-1:report-ready");
    }

    #[tokio::test]
    async fn a_no_sources_retry_re_plans_but_never_re_scopes() {
        // The retry path re-enters at Plan, not Scope: the person already
        // told the run what they meant, and the retries plan against that.
        let (w, deps) = make_world(WorldSpec::default());
        w.lock().unwrap().all_searches_dead = true;
        let out = drive_run(&deps, &input(ResearchDepth::Brief), None).await;
        assert_eq!(out.error.as_deref(), Some(NO_SOURCES));
        let g = w.lock().unwrap();
        assert_eq!(g.planned, 3, "the initial plan plus two retries");
        assert_eq!(g.scoped, 1, "the scope call is spent once per run");
        // And every re-plan still carried the read.
        assert!(g.planned_notes.iter().all(|n| n.is_some()));
    }

    #[tokio::test]
    async fn a_vague_ask_with_nobody_to_ask_proceeds_on_its_read() {
        // Ownerless run, no discussion: the questions have nowhere to go, and
        // parking anyway would be ticket #5 again — a run that reads as
        // working while it waits on a person who was never asked.
        let (w, deps) = make_world(WorldSpec {
            scope_vague: true,
            has_conversation: false,
            ..Default::default()
        });
        let inp = ResearchInput {
            owner_user_id: None,
            ..input(ResearchDepth::Brief)
        };
        let out = drive_run(&deps, &inp, None).await;
        assert!(out.error.is_none());
        assert!(out.parked.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.posted.len(), 0);
        assert!(
            g.planned_notes[0].is_some(),
            "the read still reaches the plan"
        );
        assert_eq!(g.searched.len(), 3);
    }

    #[tokio::test]
    async fn a_silent_scoper_never_wedges_the_run() {
        // The Null failure policy: no verdict at all — a 502, a repair miss —
        // and the run starts with a plain read, exactly as it would have
        // before the scope step existed. Scope asks; it never blocks.
        let (w, deps) = make_world(WorldSpec {
            scope_none: true,
            ..Default::default()
        });
        let out = drive_run(&deps, &input(ResearchDepth::Brief), None).await;
        assert!(out.error.is_none());
        assert!(out.parked.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.scoped, 1);
        assert_eq!(
            g.posted[0],
            ("run-1:scope".to_string(), "On it.".to_string())
        );
        assert_eq!(g.planned_notes[0].as_deref(), Some("On it."));
        assert_eq!(g.searched.len(), 3);
    }

    #[tokio::test]
    async fn the_report_ready_turn_lands_in_the_discussion() {
        let (w, deps) = make_world(WorldSpec::default());
        let out = drive_run(&deps, &input(ResearchDepth::Brief), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        let (marker, body) = &g.posted[1];
        assert_eq!(marker, "run-1:report-ready");
        assert!(body.starts_with("Report ready: **"));
        assert!(body.contains("3 sources"));
        assert!(body.contains("[Open it beside this discussion](/research/run-1)"));
    }

    // ── The dials ───────────────────────────────────────────────────────────

    #[test]
    fn a_mode_nobody_dialled_is_exactly_its_preset() {
        for mode in [
            ResearchDepth::Recon,
            ResearchDepth::Brief,
            ResearchDepth::Expedition,
        ] {
            let dials = Dials::from_mode(mode);
            assert!(dials.validate().is_ok(), "{mode:?}");
            let budget = budget_for_dials(mode, dials);
            assert_eq!(budget.rounds, dials.rounds(), "{mode:?}");
            assert_eq!(budget.queries, dials.queries(), "{mode:?}");
            // The dials say how much work; the mode keeps everything else it
            // ever said.
            assert_eq!(budget.blurb, base_budget(mode).blurb, "{mode:?}");
            assert_eq!(budget.search, base_budget(mode).search, "{mode:?}");
        }
        // Recon and brief are the two shapes that existed before the dials,
        // and they still read exactly the same: one pass, and one planned
        // round of three.
        let recon = Dials::from_mode(ResearchDepth::Recon);
        assert_eq!((recon.rounds(), recon.queries()), (1, 1));
        let brief = Dials::from_mode(ResearchDepth::Brief);
        assert_eq!((brief.rounds(), brief.queries()), (1, 3));
    }

    #[test]
    fn the_three_maps_are_the_numbers_every_surface_promises() {
        let d = |effort, breadth, sources| Dials {
            effort,
            breadth,
            sources,
        };
        assert_eq!(
            [
                d(1, 1, 1).rounds(),
                d(2, 1, 1).rounds(),
                d(3, 1, 1).rounds()
            ],
            [1, 2, 3]
        );
        assert_eq!(
            [
                d(1, 1, 1).queries(),
                d(1, 2, 1).queries(),
                d(1, 3, 1).queries()
            ],
            [1, 3, 4]
        );
        assert_eq!(
            [
                d(1, 1, 1).max_sources(),
                d(1, 1, 2).max_sources(),
                d(1, 1, 3).max_sources()
            ],
            [6, 12, 24]
        );
    }

    #[test]
    fn validate_names_the_field_it_refuses_so_a_400_can_point_at_it() {
        for ok in [(1, 1, 1), (3, 3, 3), (2, 1, 3)] {
            let dials = Dials {
                effort: ok.0,
                breadth: ok.1,
                sources: ok.2,
            };
            assert!(dials.validate().is_ok(), "{dials:?}");
        }
        for (bad, field) in [
            ((0, 2, 2), "effort"),
            ((4, 2, 2), "effort"),
            ((2, 0, 2), "breadth"),
            ((2, 9, 2), "breadth"),
            ((2, 2, 0), "sources"),
            ((2, 2, 4), "sources"),
        ] {
            let err = Dials {
                effort: bad.0,
                breadth: bad.1,
                sources: bad.2,
            }
            .validate()
            .expect_err("out of band");
            assert!(err.starts_with(field), "{err}");
        }
        // Out of band and past the gate anyway — the maps saturate rather than
        // deciding a paid run's budget by panic.
        let wild = Dials {
            effort: 9,
            breadth: 0,
            sources: 9,
        };
        assert_eq!(
            (wild.rounds(), wild.queries(), wild.max_sources()),
            (3, 1, 24)
        );
    }

    #[test]
    fn a_dialled_input_outranks_the_mode_and_a_broken_one_falls_back_to_it() {
        let dialled = ResearchInput {
            dials: Some(Dials {
                effort: 3,
                breadth: 1,
                sources: 1,
            }),
            ..input(ResearchDepth::Brief)
        };
        assert_eq!(effective_dials(&dialled).rounds(), 3);
        // A run is never ended over a dial: the route validates and names the
        // field, and anything that reaches a driver anyway runs the preset.
        let broken = ResearchInput {
            dials: Some(Dials {
                effort: 7,
                breadth: 1,
                sources: 1,
            }),
            ..input(ResearchDepth::Brief)
        };
        assert_eq!(
            effective_dials(&broken),
            Dials::from_mode(ResearchDepth::Brief)
        );
    }

    #[test]
    fn an_older_deploys_checkpoint_and_input_still_re_enter() {
        // What a row written before the dials existed carries. The cap absent
        // is NO CAP — a run in flight across the deploy finishes on the budget
        // it started with rather than refusing to deserialize.
        let cp: ResearchCheckpoint = serde_json::from_value(json!({
            "stage": "search",
            "searchModel": "sonar",
            "searchSupplier": null,
            "rounds": 3,
            "perRound": 4,
            "round": 2,
            "plan": ["q"],
            "done": 0,
            "queriesRun": 4,
            "findings": ["### Query: q\nwhat it found [1]"],
            "sources": [],
            "searchFailed": false,
            "retries": 0,
            "report": null,
            "artifactId": null
        }))
        .expect("a checkpoint an older deploy wrote still re-enters");
        assert_eq!(cp.max_sources, 0);
        let thirty: Vec<ResearchSource> = (1..=30).map(source).collect();
        assert_eq!(capped(&thirty, cp.max_sources).len(), 30, "zero is no cap");

        let inp: ResearchInput = serde_json::from_value(json!({
            "question": "what changed in postgres 17",
            "mode": "brief",
            "agentModel": "nomad",
            "ownerUserId": "user-1",
            "requestedBy": "user-1"
        }))
        .expect("an input an older deploy wrote still re-enters");
        assert_eq!(inp.dials, None);
        assert_eq!(
            effective_dials(&inp),
            Dials::from_mode(ResearchDepth::Brief)
        );
    }

    #[test]
    fn the_cap_keeps_the_lowest_indices_because_that_is_what_the_findings_cite() {
        let all: Vec<ResearchSource> = (1..=10).map(source).collect();
        assert_eq!(
            capped(&all, 4).iter().map(|s| s.idx).collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
        // At the cap and above it, nothing is dropped.
        assert_eq!(capped(&all, 10).len(), 10);
        assert_eq!(capped(&all, 99).len(), 10);
        // A checkpoint whose sources came back out of order still keeps the
        // lowest NUMBERS, not the first rows.
        let mut reversed = all.clone();
        reversed.reverse();
        assert_eq!(
            capped(&reversed, 3)
                .iter()
                .map(|s| s.idx)
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
    }

    #[tokio::test]
    async fn the_sources_dial_caps_what_the_report_cites_not_what_the_run_read() {
        // Twenty angles, twelve sources, and the lowest sources dial: the
        // report stands on six of them, and the run still records all twelve.
        let (w, deps) = make_world(WorldSpec::default());
        let inp = ResearchInput {
            dials: Some(Dials {
                effort: 3,
                breadth: 3,
                sources: 1,
            }),
            ..input(ResearchDepth::Expedition)
        };
        let out = drive_run(&deps, &inp, None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.searched.len(), 12);
        // The Sources section is one line per source the report may stand on.
        let body = &g.written[0].1;
        assert_eq!(body.matches("https://example.com/").count(), 6);
        assert!(body.contains("\n6. ["));
        assert!(!body.contains("\n7. ["));
        // The record is not capped: the citation rows say what was read, and
        // the report says what it stands on.
        assert_eq!(stats_sources(&g), 12);
        assert_eq!(g.sources_saved[0].len(), 12);
    }

    // ── Enough: the judgment may only ever SHORTEN a run ────────────────────

    #[tokio::test]
    async fn enough_after_round_one_writes_the_report_and_never_plans_round_two() {
        let (w, deps) = make_world(WorldSpec {
            enough_true: true,
            ..Default::default()
        });
        let out = drive_run(&deps, &two_round(ResearchDepth::Brief), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        // Round one's plan and nothing after it: the round the budget still
        // had is the round the judgment saved.
        assert_eq!(g.planned, 1);
        assert_eq!(g.searched, ["angle 1.1"]);
        assert_eq!(g.enough_asks, [(1, 2)]);
        // And the run finished a real report off that one round.
        assert_eq!(g.synthesized, 1);
        assert_eq!(g.finished.len(), 1);
        assert!(g.written[0].1.contains("A report"));
    }

    #[tokio::test]
    async fn a_no_from_the_judgment_runs_the_round_the_budget_bought() {
        // The default world answers no, which is also what an install with no
        // decision model configured answers: the loop is unchanged.
        let (w, deps) = make_world(WorldSpec::default());
        let out = drive_run(&deps, &two_round(ResearchDepth::Brief), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.planned, 2);
        assert_eq!(g.searched, ["angle 1.1", "angle 2.1"]);
        // Asked after round one and NOT after round two.
        assert_eq!(g.enough_asks, [(1, 2)]);
    }

    #[tokio::test]
    async fn the_last_round_is_never_asked_because_there_is_nothing_to_save() {
        // A brief is one round, so its only boundary is the end of the run — a
        // judgment there could only spend a call to agree with what the next
        // step was going to do anyway.
        let (w, deps) = make_world(WorldSpec {
            enough_true: true,
            ..Default::default()
        });
        let out = drive_run(&deps, &input(ResearchDepth::Brief), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert!(g.enough_asks.is_empty());
        assert_eq!(g.searched.len(), 3);
    }

    #[tokio::test]
    async fn a_round_that_found_nothing_citable_is_never_asked() {
        // "Do these findings answer the ask" needs findings. A round whose
        // every query died has failure notes and no sources, and what answers
        // that is the no-sources retry, not a judgment.
        let (w, deps) = make_world(WorldSpec {
            enough_true: true,
            ..Default::default()
        });
        w.lock().unwrap().all_searches_dead = true;
        let out = drive_run(&deps, &two_round(ResearchDepth::Brief), None).await;
        assert_eq!(out.error.as_deref(), Some(NO_SOURCES));
        assert!(w.lock().unwrap().enough_asks.is_empty());
    }

    // ── Resume ──────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn re_enters_mid_round_without_re_running_a_completed_query() {
        let (w, deps) = make_world(WorldSpec::default());
        // Step 1 is `begin`, 2 is `scope`, 3 is `plan`, 4/5/6 are the three
        // searches. Killing the checkpoint AFTER the second search is the
        // deploy landing mid-round.
        let out = drive_run(&deps, &input(ResearchDepth::Brief), Some(5)).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        // Three distinct angles, and the ONE re-billed call is the query that
        // was in flight when the process died — not the round, and not the run.
        assert_eq!(
            g.searched,
            ["angle 1.1", "angle 1.2", "angle 1.2", "angle 1.3"]
        );
        assert_eq!(g.planned, 1);
        // And the report still cites every source exactly once: the registry is
        // rebuilt from the checkpoint, so the resumed run does not renumber.
        assert_eq!(g.finished.len(), 1);
        assert_eq!(stats_sources(&g), 3);
    }

    #[tokio::test]
    async fn a_restart_is_not_an_error_anywhere() {
        // Steps 10 (save) and 11 (publish) are excluded on purpose: re-running
        // save is the repeat-write case `a_repeated_save_rewrites_the_same_
        // body_not_a_second_report` owns.
        for kill_at in 1..=9 {
            let (w, deps) = make_world(WorldSpec::default());
            let out = drive_run(&deps, &input(ResearchDepth::Brief), Some(kill_at)).await;
            // The sentence this whole port exists to delete has no path left to
            // reach: nothing wrote a failure on the research record, and the
            // run finished with a report.
            assert!(out.error.is_none(), "killed after step {kill_at}");
            let g = w.lock().unwrap();
            assert!(g.failed.is_empty(), "killed after step {kill_at}");
            assert_eq!(g.finished.len(), 1, "killed after step {kill_at}");
        }
    }

    #[tokio::test]
    async fn a_resumed_expedition_re_searches_one_query_not_the_run() {
        let (w, deps) = make_world(WorldSpec::default());
        let out = drive_run(&deps, &input(ResearchDepth::Expedition), Some(9)).await;
        assert!(out.error.is_none());
        // Twelve queries plus exactly one repeat.
        assert_eq!(w.lock().unwrap().searched.len(), 13);
    }

    // ── The report artifact ─────────────────────────────────────────────────
    //
    // A recon run's steps, in order: 1 begin, 2 search, 3 plan (the round is
    // over, so this one only advances it), 4 synthesize, 5 artifact, 6 save,
    // 7 publish.

    #[tokio::test]
    async fn a_killed_synthesis_does_not_produce_two_artifacts() {
        let (w, deps) = make_world(WorldSpec::default());
        let out = drive_run(&deps, &input(ResearchDepth::Recon), Some(4)).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.synthesized, 2); // re-billed — the declared at-least-once cost
        assert_eq!(g.created.len(), 1);
        assert_eq!(g.written.len(), 1);
        assert_eq!(g.finished[0].0, "art-1");
    }

    #[tokio::test]
    async fn a_crash_between_creating_and_checkpointing_still_writes_one_report() {
        // THE window: the artifact exists and no checkpoint says so. The link
        // is what the next entry finds it by.
        let (w, deps) = make_world(WorldSpec::default());
        let out = drive_run(&deps, &input(ResearchDepth::Recon), Some(5)).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.created.len(), 1);
        assert_eq!(g.written.len(), 1);
        assert_eq!(g.written[0].0, "art-1");
    }

    #[tokio::test]
    async fn reuses_the_artifact_a_previous_entry_linked_even_with_no_checkpoint() {
        // The worst version: the process died between `create_artifact` and the
        // link's own statement never mattered because the link IS how the next
        // entry finds it. A run resumed against a link it did not write reuses
        // it.
        let (w, deps) = make_world(WorldSpec::default());
        w.lock().unwrap().link = Some("art-from-a-dead-driver".into());
        let out = drive_run(&deps, &input(ResearchDepth::Recon), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.created.len(), 0);
        assert_eq!(g.written[0].0, "art-from-a-dead-driver");
    }

    #[tokio::test]
    async fn a_repeated_save_rewrites_the_same_body_not_a_second_report() {
        let (w, deps) = make_world(WorldSpec::default());
        drive_run(&deps, &input(ResearchDepth::Recon), Some(6)).await;
        let g = w.lock().unwrap();
        assert_eq!(g.created.len(), 1);
        assert_eq!(g.written.len(), 2);
        assert_eq!(g.written[0].1, g.written[1].1);
        assert_eq!(g.finished.len(), 2);
        assert_eq!(g.finished[0].0, g.finished[1].0);
    }

    #[tokio::test]
    async fn notifies_once_on_a_clean_run_and_the_bell_is_last() {
        let (w, deps) = make_world(WorldSpec::default());
        let out = drive_run(&deps, &input(ResearchDepth::Recon), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.indexed, 1);
        assert_eq!(g.notified, 1);
    }

    #[tokio::test]
    async fn an_owned_org_run_publishes_org_and_skips_the_personal_grants() {
        // The ladder stamps the chatting human as an org-agent run's owner, so
        // "owned" no longer implies "personal": the row's org flag rides the
        // report write (org reach, however owned), and the personal share
        // grants are never even fetched.
        let (w, deps) = make_world(WorldSpec {
            org_run: true,
            ..Default::default()
        });
        // The default input IS an owned run (owner user-1) — that is the
        // point: owned and org at once.
        let out = drive_run(&deps, &input(ResearchDepth::Brief), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.report_org, [true]);
        assert_eq!(g.member_fetches, 0);
    }

    #[tokio::test]
    async fn a_personal_run_fetches_its_share_grants() {
        let (w, deps) = make_world(WorldSpec::default());
        let out = drive_run(&deps, &input(ResearchDepth::Brief), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(g.report_org, [false]);
        assert_eq!(g.member_fetches, 1);
    }

    // ── Nothing citable: the run answers itself ─────────────────────────────
    // This suite was rewritten when the park was removed (2026-08-28, ticket
    // #5: two runs sat 'awaiting' for hours reading as working ones). The
    // harness retries by itself and then fails; nobody is ever asked.

    #[tokio::test]
    async fn retries_by_itself_nobody_is_asked_the_run_never_parks() {
        let (w, deps) = make_world(WorldSpec::default());
        w.lock().unwrap().all_searches_dead = true;
        let out = drive_run(&deps, &input(ResearchDepth::Recon), None).await;
        // One initial pass plus two retries — MAX_NO_SOURCE_RETRIES, then the
        // end.
        assert_eq!(out.error.as_deref(), Some(NO_SOURCES));
        let g = w.lock().unwrap();
        // A retried RECON re-searches its one query — it does not quietly
        // acquire the planning stage its mode does not have.
        assert_eq!(
            g.searched,
            [
                "what changed in postgres 17",
                "what changed in postgres 17",
                "what changed in postgres 17"
            ]
        );
        assert_eq!(g.planned, 0);
        // And the domain record carries the failure, so the question can be
        // asked again.
        assert_eq!(g.failed, [NO_SOURCES]);
    }

    #[tokio::test]
    async fn a_transient_outage_answers_itself_the_retry_round_completes_the_run() {
        let (w, deps) = make_world(WorldSpec::default());
        {
            let mut g = w.lock().unwrap();
            g.all_searches_dead = true;
            g.revive_after = Some(1); // dead for the first search only
        }
        let out = drive_run(&deps, &input(ResearchDepth::Recon), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(
            g.searched,
            ["what changed in postgres 17", "what changed in postgres 17"]
        );
        assert_eq!(stats_sources(&g), 1);
        assert!(g.written[0].1.contains("A report"));
    }

    #[tokio::test]
    async fn one_dead_query_costs_one_angle_not_the_run() {
        let (w, deps) = make_world(WorldSpec::default());
        w.lock().unwrap().dead_queries.insert("angle 1.2".into());
        let out = drive_run(&deps, &input(ResearchDepth::Brief), None).await;
        assert!(out.error.is_none());
        let g = w.lock().unwrap();
        assert_eq!(stats_sources(&g), 2);
        assert!(g.written[0].1.contains("A report"));
    }

    // ── The failure mirror, and who may decide ──────────────────────────────

    #[tokio::test]
    async fn a_failed_synthesis_lands_on_the_research_record_and_writes_no_artifact() {
        let (w, deps) = make_world(WorldSpec {
            synthesize_error: Some(
                "harness \"research-synthesis\" could not reach \"nomad\": persona gateway 502"
                    .into(),
            ),
            ..Default::default()
        });
        let out = drive_run(&deps, &input(ResearchDepth::Recon), None).await;
        assert!(out.result.is_none());
        let g = w.lock().unwrap();
        assert!(g.created.is_empty());
        assert!(g.written.is_empty());
        assert!(g.failed[0].contains("persona gateway 502"));
    }

    #[tokio::test]
    async fn stops_when_the_research_record_has_been_deleted() {
        let (w, deps) = make_world(WorldSpec::default());
        w.lock().unwrap().row_exists = false;
        let inp = input(ResearchDepth::Brief);
        let checkpoint = json!({
            "stage": "plan",
            "searchModel": "sonar",
            "searchSupplier": null,
            "rounds": 1,
            "perRound": 3,
            "round": 1,
            "plan": [],
            "done": 0,
            "queriesRun": 0,
            "findings": [],
            "sources": [],
            "searchFailed": false,
            "retries": 0,
            "report": null,
            "artifactId": null
        });
        let mut row = row_for(&inp);
        row.checkpoint = checkpoint.clone();
        let res = research_step(
            RunStepContext {
                activity: talaria_runs_define::StepActivity::new(),
                run: row,
                input: serde_json::to_value(&inp).unwrap(),
                checkpoint,
                decision: None,
                signal: StepSignal::channel().1,
                log: Arc::new(|_| ()),
                attempt: 0,
            },
            &deps,
        )
        .await
        .unwrap();
        let StepResult::Done { result } = res else {
            panic!("a deleted record ends the run, got {res:?}");
        };
        assert_eq!(result, json!({ "deleted": true }));
        assert_eq!(w.lock().unwrap().planned, 0);
    }

    #[tokio::test]
    async fn asks_the_owner_and_the_admins_only_for_a_run_nobody_owns() {
        let row = row_for(&input(ResearchDepth::Brief));
        assert_eq!(
            audience(&row),
            Authority::User {
                user_ids: vec!["user-1".into()]
            }
        );
        let ownerless = RunRow {
            owner_user_id: None,
            ..row.clone()
        };
        assert_eq!(audience(&ownerless), Authority::Admin { on_board: None });
    }

    #[tokio::test]
    async fn an_abandoned_step_is_not_recorded_as_a_research_failure() {
        // A lost lease aborts the step; the run is not failed, another instance
        // resumes it. Writing `error` on the research record there would put a
        // failure on a run that is still working.
        let (tx, signal) = StepSignal::channel();
        let (w, deps) = make_world(WorldSpec {
            abort_tx: Some(tx),
            ..Default::default()
        });
        let inp = input(ResearchDepth::Recon);
        let checkpoint = json!({
            "stage": "search",
            "searchModel": "sonar",
            "searchSupplier": null,
            "rounds": 1,
            "perRound": 1,
            "round": 1,
            "plan": ["q"],
            "done": 0,
            "queriesRun": 0,
            "findings": [],
            "sources": [],
            "searchFailed": false,
            "retries": 0,
            "report": null,
            "artifactId": null
        });
        let mut row = row_for(&inp);
        row.checkpoint = checkpoint.clone();
        let res = research_step(
            RunStepContext {
                activity: talaria_runs_define::StepActivity::new(),
                run: row,
                input: serde_json::to_value(&inp).unwrap(),
                checkpoint,
                decision: None,
                signal,
                log: Arc::new(|_| ()),
                attempt: 0,
            },
            &deps,
        )
        .await;
        assert!(res.is_err());
        assert!(w.lock().unwrap().failed.is_empty());
    }

    // ── Report grants ─────────────────────────────────────────────────────

    #[test]
    fn a_personal_report_grants_its_members_and_its_agent() {
        let grants = personal_report_grants(&["u-1".into()], "gregasaurus-personal");
        assert_eq!(grants.len(), 2, "the shared member and the run's agent");
        assert_eq!(grants[0].principal_type, "user");
        assert_eq!(grants[0].principal_id, "u-1");
        assert_eq!(grants[0].role, "editor");
        assert_eq!(grants[1].principal_type, "agent");
        assert_eq!(grants[1].principal_id, "gregasaurus-personal");
        assert_eq!(grants[1].role, "viewer");
    }

    #[test]
    fn an_unshared_personal_report_is_still_readable_by_its_agent() {
        // The gate's own vocabulary, so the grant and the gate cannot drift:
        // a private report with these grants opens for the run's agent and
        // for no other.
        let grants = personal_report_grants(&[], "gregasaurus-personal");
        let private = talaria_kb::perms::Guarded {
            owner_user_id: None,
            created_by: None,
            visibility: "private".into(),
            edit_policy: "editors".into(),
        };
        assert!(talaria_kb::perms::can_read_agent(
            &private,
            "gregasaurus-personal",
            None,
            &grants,
            &[],
        ));
        assert!(!talaria_kb::perms::can_read_agent(
            &private,
            "leo-engineering",
            None,
            &grants,
            &[],
        ));
    }
}
