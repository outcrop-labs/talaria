// /api/tasks/{id}. One ticket.
// GET → full detail (task, comments, activity, watchers, reviews, judge,
// links, usage; + workflows for an agent caller). PUT → update; the
// human-in-the-loop guardrails live in update_task, not here — agents may
// triage but cannot self-assign or move to done, and take a ticket out of
// review only on a person's proven ask (`conversationId`, the thread they
// asked in; talaria-tasks `asked`). DELETE → owner/editor.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use talaria_agent_auth::{AgentSubject, agent_caller};
use talaria_boards::{board_allows_agent, board_role, can_edit, invalid_assignee, list_audience};
use talaria_body::{
    NumKind, nullish_datetime_member, nullish_enum_member, nullish_member, optional_boolean_member,
    optional_enum_member, optional_max_string_member, optional_number_member,
    optional_string_array_member, optional_string_member, optional_uuid_array_member,
    optional_uuid_member, parse,
};
use talaria_error::{house_error, internal, object_or_400};
use talaria_mentions::{MentionOpts, MentionSender, Mentionee, TicketScope, notify_added_mentions};
use talaria_notify::{NotifyDeps, NotifyEntity, entity};
use talaria_refs::{MessageRef, RefChip, RefUser, resolve_refs};
use talaria_session::{SessionUser, require_user};
use talaria_state::AppState;
use talaria_task_const::{EFFORTS, PRIORITIES, TICKET_COLORS};
use talaria_tasks::{
    AskClaim, TaskActor, TaskDeps, TaskError, TaskPatch, delete_task, get_task, get_task_full,
    update_task,
};
use talaria_uploads::resolve_attachments;
use talaria_workflows::MatchTarget;

pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let id = match super::resolve_task_path(&state.pg, &id).await {
        Ok(id) => id,
        Err(resp) => return Ok(resp),
    };
    // 404 comes BEFORE any auth: a ticket's existence is not revealed by who
    // asks about it — unknown id and no session answer the same 404.
    let full = match get_task_full(&state.pg, &id).await {
        Ok(Some(f)) => f,
        Ok(None) => return Ok(house_error(StatusCode::NOT_FOUND, "not found")),
        Err(e) => return Ok(internal("[tasks] full read failed", e)),
    };
    let caller = agent_caller(&state.pg, &headers).await?;
    if let Some(caller) = caller {
        // The CALLER, not its model — board policy's elevated bypass is only
        // for an identity that was proven, never merely asserted.
        let allowed = match board_allows_agent(
            &state.pg,
            &full.task.board_id,
            &AgentSubject::Caller(caller),
        )
        .await
        {
            Ok(a) => a,
            Err(e) => return Ok(internal("[tasks] agent policy read on GET task failed", e)),
        };
        if !allowed {
            return Ok(house_error(StatusCode::FORBIDDEN, "forbidden"));
        }
        let target = MatchTarget {
            title: &full.task.title,
            description: full.task.description.as_deref(),
            tags: &full.task.tags,
            board_id: &full.task.board_id,
        };
        // The judged pass: every keyword match, plus any workflow a decision
        // model says applies despite the keywords missing. Identical to
        // `workflows_for_task` whenever the port is off, which is the default.
        let workflows = match talaria_workflows::workflows_for_task_judged(&state, &target).await {
            Ok(w) => w,
            Err(e) => return Ok(internal("[tasks] workflow read on GET task failed", e)),
        };
        // The detail body plus a one-off `workflows` payload — the list an
        // agent caller dispatches against.
        let mut body = match serde_json::to_value(&full) {
            Ok(v) => v,
            Err(e) => return Ok(internal("[tasks] full detail serialize failed", e)),
        };
        if let Some(obj) = body.as_object_mut() {
            obj.insert(
                "workflows".into(),
                serde_json::to_value(&workflows).unwrap_or(Value::Array(vec![])),
            );
        }
        return Ok(Json(body).into_response());
    }
    let user = require_user(&state, &headers).await?;
    Ok(
        match board_role(&state.pg, &user.id, &full.task.board_id).await {
            Ok(Some(_)) => Json(full).into_response(),
            Ok(None) => house_error(StatusCode::FORBIDDEN, "forbidden"),
            Err(e) => internal("[tasks] role read on GET task failed", e),
        },
    )
}

/// The PUT's `refs` member — an optional array (max 3) of {type, id}
/// objects. Nested, so it reads by hand: the messages follow element-then-
/// key order, and the first error is the one answered.
fn refs_member(obj: &serde_json::Map<String, Value>) -> Result<Option<Vec<MessageRef>>, String> {
    match obj.get("refs") {
        None => Ok(None),
        Some(Value::Null) => Err("Invalid input: expected array, received null".into()),
        Some(Value::Array(items)) => {
            if items.len() > 3 {
                return Err(talaria_body::array_too_big_msg(3));
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(entry) = item.as_object() else {
                    return Err(format!(
                        "Invalid input: expected object, received {}",
                        talaria_body::zod_type_name(item)
                    ));
                };
                let ref_type = talaria_body::enum_member(entry, "type", &["kb-doc", "artifact"])?;
                let id = talaria_body::uuid_member(entry, "id")?;
                out.push(MessageRef { ref_type, id });
            }
            Ok(Some(out))
        }
        Some(v) => Err(format!(
            "Invalid input: expected array, received {}",
            talaria_body::zod_type_name(v)
        )),
    }
}

/// One PUT caller: an agent that passed board policy, or a human that can
/// edit. Carries the session user for the ref ACL (agents attach uploads but
/// not knowledge/artifact refs — no session to check against).
enum PatchActor {
    /// `proven`: the caller's own key, not the legacy shared one — the only
    /// caller whose `conversationId` can cite a person's ask.
    Agent {
        model: String,
        proven: bool,
    },
    Human {
        actor: TaskActor,
        user: SessionUser,
    },
}

pub async fn put(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let id = match super::resolve_task_path(&state.pg, &id).await {
        Ok(id) => id,
        Err(resp) => return Ok(resp),
    };
    let task = match get_task(&state.pg, &id).await {
        Ok(Some(t)) => t,
        Ok(None) => return Ok(house_error(StatusCode::NOT_FOUND, "not found")),
        Err(e) => return Ok(internal("[tasks] read on PUT task failed", e)),
    };
    let caller = agent_caller(&state.pg, &headers).await?;
    let who = if let Some(caller) = caller {
        // Identity comes from the credential, so board policy is
        // unconditional — there is no unnamed caller to wave through. Pass
        // the CALLER so the elevated-assistant bypass sees `legacy`.
        let allowed = match board_allows_agent(
            &state.pg,
            &task.board_id,
            &AgentSubject::Caller(caller.clone()),
        )
        .await
        {
            Ok(a) => a,
            Err(e) => return Ok(internal("[tasks] agent policy read on PUT task failed", e)),
        };
        if !allowed {
            return Ok(house_error(
                StatusCode::FORBIDDEN,
                &format!("agent \"{}\" is not allowed on this board", caller.model),
            ));
        }
        PatchActor::Agent {
            proven: caller.proven(),
            model: caller.model,
        }
    } else {
        let user = require_user(&state, &headers).await?;
        let role = match board_role(&state.pg, &user.id, &task.board_id).await {
            Ok(r) => r,
            Err(e) => return Ok(internal("[tasks] role read on PUT task failed", e)),
        };
        if !can_edit(role.as_deref()) {
            return Ok(house_error(StatusCode::FORBIDDEN, "forbidden"));
        }
        let actor = TaskActor::human(
            user.email
                .clone()
                .or_else(|| user.name.clone())
                .unwrap_or_else(|| "user".into()),
        );
        PatchActor::Human { actor, user }
    };
    let (actor, session_user, proven_agent) = match who {
        PatchActor::Agent { model, proven } => (TaskActor::agent(model), None, Some(proven)),
        PatchActor::Human { actor, user } => (actor, Some(user), None),
    };
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    // Patch, in schema declaration order — the FIRST failing field is the
    // one answered.
    // `status`'s min(1) is not cosmetic: `""` was once a legal patch value,
    // and it is falsy, so every presence-turned-truthiness guard in
    // update_task skipped on a write that then stored an empty column — the
    // route schema and the library both refuse it now.
    let title = match optional_string_member(obj, "title", 300) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let description = match nullish_member(obj, "description", |o, k| {
        optional_max_string_member(o, k, 20_000)
    }) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let status = match optional_string_member(obj, "status", 40) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let priority = match optional_enum_member(obj, "priority", PRIORITIES) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let effort = match nullish_member(obj, "effort", |o, k| nullish_enum_member(o, k, EFFORTS)) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let assignees = match optional_string_array_member(obj, "assignees", 0, 200, 20) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let due_date = match nullish_member(obj, "dueDate", nullish_datetime_member) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let start_date = match nullish_member(obj, "startDate", nullish_datetime_member) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let color = match nullish_member(obj, "color", |o, k| {
        nullish_enum_member(o, k, TICKET_COLORS)
    }) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    // tags elements carry min(1) — `[""]` once minted a blank label on the
    // board. `[]` stays legal: it clears the labels.
    let tags = match optional_string_array_member(obj, "tags", 1, 40, 20) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let outcome = match nullish_member(obj, "outcome", |o, k| {
        optional_max_string_member(o, k, 50_000)
    }) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let resolution = match nullish_member(obj, "resolution", |o, k| {
        optional_max_string_member(o, k, 50_000)
    }) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let error_message = match nullish_member(obj, "errorMessage", |o, k| {
        optional_max_string_member(o, k, 50_000)
    }) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let archived = match optional_boolean_member(obj, "archived") {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let estimated_hours = match nullish_member(obj, "estimatedHours", |o, k| {
        talaria_body::nullable_number_member(o, k, NumKind::Float, 0.0, 999.0)
    }) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let parent_id = match nullish_member(obj, "parentId", optional_uuid_member) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let add_time_spent_seconds = match optional_number_member(
        obj,
        "addTimeSpentSeconds",
        NumKind::Float,
        0.0,
        86_400.0 * 30.0,
    ) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    // Full replacement list, same contract as chat messages: upload ids +
    // knowledge/artifact refs. Omit both to leave attachments unchanged.
    let attachment_ids = match optional_uuid_array_member(obj, "attachmentIds", 20) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let refs = match refs_member(obj) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    // Agents: the conversation or channel a person asked for this move out of
    // review in. A claim update_task proves (talaria-tasks `asked`).
    let conversation_id = match optional_uuid_member(obj, "conversationId") {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    // Only a claim, read only for a move out of review. A person's own write
    // has no use for it, so theirs is ignored.
    let ask = match (proven_agent, conversation_id) {
        (Some(proven_caller), Some(thread_id)) => Some(AskClaim {
            thread_id,
            proven_caller,
        }),
        _ => None,
    };
    // Human-in-the-loop guardrails (assignment, sign-off, archival) belong
    // to the ACTOR, not this route: update_task enforces them for every
    // caller, so nothing agent-specific happens here.
    match invalid_assignee(
        &state.pg,
        &task.board_id,
        assignees.as_deref().unwrap_or(&[]),
    )
    .await
    {
        Ok(None) => {}
        Ok(Some(bad)) => return Ok(house_error(StatusCode::BAD_REQUEST, &bad)),
        Err(e) => return Ok(internal("[tasks] assignee check on PUT task failed", e)),
    }
    let attachments = if attachment_ids.is_some() || refs.is_some() {
        // Resolve to canonical chips server-side (never trust client
        // metadata). Refs are ACL-checked against the attacher, so agent
        // callers (no session) attach uploads but not knowledge/artifact
        // refs.
        let uploads =
            match resolve_attachments(&state.pg, attachment_ids.as_deref().unwrap_or(&[])).await {
                Ok(u) => u,
                Err(e) => return Ok(internal("[tasks] attachment resolve failed", e)),
            };
        let chips: Vec<RefChip> = if let Some(user) = session_user.as_ref() {
            let ref_user = RefUser {
                id: &user.id,
                email: user.email.as_deref(),
                name: user.name.as_deref(),
            };
            match resolve_refs(&state.pg, &ref_user, refs.as_deref().unwrap_or(&[])).await {
                Ok(c) => c,
                Err(e) => return Ok(internal("[tasks] ref resolve failed", e)),
            }
        } else {
            Vec::new()
        };
        let mut list: Vec<Value> = uploads
            .iter()
            .filter_map(|u| serde_json::to_value(u).ok())
            .collect();
        list.extend(chips.iter().filter_map(|c| serde_json::to_value(c).ok()));
        Some(Value::Array(list))
    } else {
        None
    };
    // The mention check (below, after the write) reads the description the
    // PATCH carried, so it survives the patch's move into update_task.
    let description_input = description.clone();
    let patch = TaskPatch {
        title,
        description,
        status,
        priority,
        effort,
        assignees,
        due_date,
        start_date,
        color,
        tags,
        outcome,
        resolution,
        error_message,
        archived,
        estimated_hours,
        parent_id,
        attachments,
        add_time_spent_seconds,
        status_note: None,
        quiet: false,
        ask,
    };
    let deps = TaskDeps::from_route(state.pg.clone(), state.redis().await.ok());
    // A description that GAINS an @mention notifies the people it gains —
    // only them. The whole text used to be re-run on every save, so each
    // punctuation fix re-told everyone already mentioned (55 rapid edits were
    // 55 rows). Only on actual change, never on other patches. Everything it
    // needs is read HERE, before the write.
    let mention = (description_input.is_some()
        && description_input != Some(task.description.clone()))
    .then(|| {
        let (sender_id, sender_label) = match session_user.as_ref() {
            Some(user) => (
                user.id.clone(),
                user.name.clone().unwrap_or_else(|| actor.id.clone()),
            ),
            None => (
                String::new(),
                talaria_api_facades::fleet::describe_agent(&actor.id).label,
            ),
        };
        AddedMentions {
            notify: deps.notify.clone(),
            board_id: task.board_id.clone(),
            task_id: task.id.clone(),
            agent_model: session_user.is_none().then(|| actor.id.clone()),
            sender_id,
            sender_label,
            before: task.description.clone().unwrap_or_default(),
            after: description_input.clone().flatten().unwrap_or_default(),
        }
    });
    // THE WRITE AND WHAT IT OWES PEOPLE RUN WHERE THE CALLER CANNOT CANCEL
    // THEM (C30). A handler future is dropped when its caller hangs up, at
    // whatever await it had reached — and a direct-api agent with a short
    // timeout hangs up after the commit, so the notify work still queued
    // behind the write's tail never ran (0 of 10 mention rows, measured).
    // A spawned task is not the caller's to drop: the handler waits on it,
    // and if it is gone the task finishes anyway.
    let write = tokio::spawn(async move {
        let updated = update_task(&deps, &id, patch, &actor).await;
        if let Ok(Some(updated)) = &updated {
            post_commit_test_pause().await;
            if let Some(job) = mention {
                job.spawn(
                    updated
                        .ticket_ref
                        .clone()
                        .unwrap_or_else(|| "a ticket".into()),
                );
            }
        }
        updated
    });
    let updated = match write.await {
        Ok(Ok(t)) => t,
        Ok(Err(TaskError::ApprovalRequired(msg))) => {
            return Ok(house_error(StatusCode::FORBIDDEN, &msg));
        }
        Ok(Err(TaskError::Refusal(msg))) => {
            return Ok(house_error(StatusCode::BAD_REQUEST, &msg));
        }
        Ok(Err(TaskError::Db(e))) => return Ok(internal("[tasks] update failed", e)),
        Err(e) => return Ok(internal("[tasks] update task failed", e)),
    };
    // No inline index or judge trigger on this path: a text edit reaches the
    // activity brain only through the opportunistic RAG sweep (keyed on
    // updated_at, at most 15 min behind), and entering a review-category
    // column fires no judge run — the reviewer gets no advisory verdict.
    Ok(Json(json!({ "task": updated })).into_response())
}

pub async fn delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers).await?;
    let id = match super::resolve_task_path(&state.pg, &id).await {
        Ok(id) => id,
        Err(resp) => return Ok(resp),
    };
    let task = match get_task(&state.pg, &id).await {
        Ok(Some(t)) => t,
        Ok(None) => return Ok(house_error(StatusCode::NOT_FOUND, "not found")),
        Err(e) => return Ok(internal("[tasks] read on DELETE task failed", e)),
    };
    let role = match board_role(&state.pg, &user.id, &task.board_id).await {
        Ok(r) => r,
        Err(e) => return Ok(internal("[tasks] role read on DELETE task failed", e)),
    };
    if !can_edit(role.as_deref()) {
        return Ok(house_error(StatusCode::FORBIDDEN, "forbidden"));
    }
    // Comments are the task room's turns: their ids are the room's channel
    // messages, read before the row dies — the delete takes the room (FK
    // cascade on task_id) and every comment's activity point out of the
    // brain too, so no dead text answers searches while a reindex is nowhere
    // in sight. The cutover carried the old conversation messages' ids
    // verbatim into the rooms, so this sweep retires those points too.
    let comment_ids: Vec<String> = sqlx::query_scalar(
        "select m.id::text from channel_messages m \
         join channels ch on ch.id = m.channel_id \
         where ch.task_id = $1::uuid",
    )
    .bind(&id)
    .fetch_all(&state.pg)
    .await
    .unwrap_or_default();
    let deps = TaskDeps::from_route(state.pg.clone(), state.redis().await.ok());
    Ok(match delete_task(&deps, &id).await {
        Ok(()) => {
            // Fire-and-forget, like the board and channel deletes.
            let pg = state.pg.clone();
            let ticket_id = id.clone();
            tokio::spawn(async move {
                let qd = talaria_api_facades::retrieval::qdrant::real_deps();
                let ed = talaria_api_facades::retrieval::embed::real_deps();
                let _ = talaria_api_facades::retrieval::sources::unindex_activity(
                    &pg, &qd, &ed, "ticket", &ticket_id,
                )
                .await;
                for cid in comment_ids {
                    let _ = talaria_api_facades::retrieval::sources::unindex_activity(
                        &pg, &qd, &ed, "comment", &cid,
                    )
                    .await;
                }
            });
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => internal("[tasks] delete failed", e),
    })
}

/// The @mention notice a description edit owes, prepared before the write
/// so nothing between the commit and its spawn awaits.
struct AddedMentions {
    notify: NotifyDeps,
    board_id: String,
    task_id: String,
    /// The agent's model id, when an agent made the edit.
    agent_model: Option<String>,
    sender_id: String,
    sender_label: String,
    before: String,
    after: String,
}

impl AddedMentions {
    /// Detached: the people the edit newly @mentions, among everyone who
    /// can see the board (`list_audience`, both legs), are told — the row
    /// about the ticket, from the editor.
    fn spawn(self, where_: String) {
        tokio::spawn(async move {
            let Ok(members) = list_audience(&self.notify.pg, &self.board_id).await else {
                return;
            };
            let members: Vec<Mentionee> = members
                .into_iter()
                .map(|m| Mentionee {
                    user_id: m.user_id,
                    name: m.name,
                    email: m.email,
                })
                .collect();
            let href = format!("/boards/{}/{}", self.board_id, self.task_id);
            notify_added_mentions(
                &self.notify,
                &members,
                &MentionSender {
                    user_id: &self.sender_id,
                    label: &self.sender_label,
                    agent_model: self.agent_model.as_deref(),
                },
                &self.before,
                &self.after,
                &where_,
                &href,
                // Each mentioned person's setting for the board decides.
                &MentionOpts {
                    entity: Some(NotifyEntity::new(entity::TASK, self.task_id.as_str())),
                    ticket: Some(TicketScope::new(
                        self.board_id.as_str(),
                        self.task_id.as_str(),
                    )),
                    ..Default::default()
                },
            )
            .await;
        });
    }
}

/// A TEST-ONLY pause after the ticket write committed, so a live check can
/// hang up between the commit and the notify work (C30): debug builds only,
/// and only with `TALARIA_TEST_POST_COMMIT_MS` set. Release builds compile it
/// to nothing.
async fn post_commit_test_pause() {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("TALARIA_TEST_POST_COMMIT_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|ms| *ms > 0)
    {
        tokio::time::sleep(std::time::Duration::from_millis(ms.min(10_000))).await;
    }
}
