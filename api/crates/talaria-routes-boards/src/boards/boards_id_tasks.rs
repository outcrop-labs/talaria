// /api/boards/{id}/tasks. GET → the board's tasks (any member, or a
// board-allowed agent; only humans
// may ask for the archived tail). POST → create a card (owner/editor, or a
// board-allowed agent → inbox). The create's guardrails ride in the library
// (create_task); this file holds the actor resolution and the body.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use talaria_agent_auth::{AgentSubject, agent_caller};
use talaria_boards::{board_allows_agent, board_role, can_edit, invalid_assignee, list_audience};
use talaria_body::{
    nullish_datetime_member, nullish_enum_member, optional_enum_member, optional_max_string_member,
    optional_string_array_member, optional_uuid_member, parse, string_member,
};
use talaria_error::{house_error, internal, object_or_400};
use talaria_mentions::{MentionOpts, MentionSender, Mentionee, TicketScope, notify_mentions_with};
use talaria_notify::NotifyDeps;
use talaria_session::require_user;
use talaria_state::AppState;
use talaria_task_const::{EFFORTS, PRIORITIES, TICKET_COLORS};
use talaria_tasks::{NewTask, create_task, list_board_tasks};
use talaria_templates::{ResolveContext, resolve_template};

/// Resolves who's calling: a board-allowed agent (by key + name), an editing
/// user, or nobody. Agents must pass the board's agent policy.
enum TaskActor {
    Agent {
        model: String,
    },
    Human {
        actor: String,
        user: talaria_session::SessionUser,
    },
}

async fn task_actor(
    state: &AppState,
    headers: &HeaderMap,
    board_id: &str,
    require_edit: bool,
    action: &str,
) -> Result<TaskActor, Response> {
    let caller = agent_caller(&state.pg, headers).await?;
    if let Some(caller) = caller {
        // Pass the CALLER, not its model: board policy's elevated-assistant
        // bypass is org-wide reach, and only a caller that PROVED its
        // identity gets it.
        let allowed =
            board_allows_agent(&state.pg, board_id, &AgentSubject::Caller(caller.clone()))
                .await
                .map_err(|e| {
                    internal(&format!("[tasks] agent policy read on {action} failed"), e)
                })?;
        if !allowed {
            let model = caller.model.clone();
            return Err(house_error(
                StatusCode::FORBIDDEN,
                &format!("agent \"{model}\" is not allowed on this board"),
            ));
        }
        return Ok(TaskActor::Agent {
            model: caller.model,
        });
    }
    let user = require_user(state, headers).await?;
    let role = board_role(&state.pg, &user.id, board_id)
        .await
        .map_err(|e| internal(&format!("[tasks] role read on {action} failed"), e))?;
    let ok = if require_edit {
        can_edit(role.as_deref())
    } else {
        role.is_some()
    };
    if !ok {
        return Err(house_error(StatusCode::FORBIDDEN, "forbidden"));
    }
    let actor = user
        .email
        .clone()
        .or_else(|| user.name.clone())
        .unwrap_or_else(|| "user".into());
    Ok(TaskActor::Human { actor, user })
}

pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    uri: Uri,
) -> Result<Response, Response> {
    if let Some(gate) = talaria_params::uuid_gate("boards", "GET tasks", &id) {
        return Ok(gate);
    }
    let who = match task_actor(&state, &headers, &id, false, "GET board tasks").await {
        Ok(w) => w,
        Err(gate) => return Err(gate),
    };
    // The archived tail is asked for by name, and only by humans — an agent
    // has no business trawling retired work.
    let include_archived = match &who {
        TaskActor::Agent { .. } => false,
        TaskActor::Human { .. } => {
            uri.query()
                .and_then(|q| {
                    url::form_urlencoded::parse(q.as_bytes())
                        .find(|(k, _)| k == "archived")
                        .map(|(_, v)| v.into_owned())
                })
                .as_deref()
                == Some("1")
        }
    };
    Ok(
        match list_board_tasks(&state.pg, &id, include_archived).await {
            Ok(tasks) => Json(json!({ "tasks": tasks })).into_response(),
            Err(e) => internal("[tasks] board list failed", e),
        },
    )
}

pub async fn post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    if let Some(gate) = talaria_params::uuid_gate("boards", "POST tasks", &id) {
        return Ok(gate);
    }
    let who = match task_actor(&state, &headers, &id, true, "POST board tasks").await {
        Ok(w) => w,
        Err(gate) => return Ok(gate),
    };
    let (is_agent, actor, session_user) = match who {
        TaskActor::Agent { model } => (true, model, None),
        TaskActor::Human { actor, user } => (false, actor, Some(user)),
    };
    let parsed = parse(&body);
    let obj = object_or_400(&parsed)?;
    let title = match string_member(obj, "title", 1, 300) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let description = match optional_max_string_member(obj, "description", 20_000) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let priority = match optional_enum_member(obj, "priority", PRIORITIES) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let effort = match nullish_enum_member(obj, "effort", EFFORTS) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let assignees = match optional_string_array_member(obj, "assignees", 0, 200, 20) {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let due_date = match nullish_datetime_member(obj, "dueDate") {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let start_date = match nullish_datetime_member(obj, "startDate") {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let color = match nullish_enum_member(obj, "color", TICKET_COLORS) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let estimated_hours = match talaria_body::nullable_number_member(
        obj,
        "estimatedHours",
        talaria_body::NumKind::Float,
        0.0,
        999.0,
    ) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let parent_id = match optional_uuid_member(obj, "parentId") {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    let tags = match optional_string_array_member(obj, "tags", 0, 40, 20) {
        Ok(v) => v.unwrap_or_default(),
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    // The column a PERSON chose for it (an "add card" in a column). Agents'
    // tickets land in the inbox, so an agent naming one is refused. Its
    // assignees never choose it (create_task).
    let status = match talaria_body::optional_string_member(obj, "status", 40) {
        Ok(v) => v,
        Err(msg) => return Ok(house_error(StatusCode::BAD_REQUEST, &msg)),
    };
    if is_agent && status.is_some() {
        return Ok(house_error(
            StatusCode::FORBIDDEN,
            "agents cannot choose a new ticket's column — it lands in the inbox for a person to place",
        ));
    }
    // Guardrail: agents create into inbox only — assignment stays a human
    // call.
    if is_agent && !assignees.is_empty() {
        return Ok(house_error(
            StatusCode::FORBIDDEN,
            "agents cannot assign tickets",
        ));
    }
    // The same human-planning fields update_task strips from an agent PATCH
    // (estimate, sub-task structure) are not an agent's to set at CREATION
    // either — otherwise a hand-rolled POST walks around the update gate and
    // an agent estimates its own work or re-parents the plan. Dropped rather
    // than refused, so the ticket still lands: same end state as creating it
    // and then being unable to patch these in.
    let (estimated_hours, parent_id) = if is_agent {
        (None, None)
    } else {
        (estimated_hours, parent_id)
    };
    // Mixed assignees: `user:<uuid>` must be a board member; bare strings
    // are agents and must pass the board's agent policy.
    match invalid_assignee(&state.pg, &id, &assignees).await {
        Ok(None) => {}
        Ok(Some(bad)) => return Ok(house_error(StatusCode::BAD_REQUEST, &bad)),
        Err(e) => return Ok(internal("[tasks] assignee check failed", e)),
    }
    // The mention test runs against the RAW body description (below), before
    // template seeding overwrites it.
    let raw_description = description.clone();
    // Templatize bare tickets: an empty description is seeded from the
    // resolved ticket template (creating agent's binding → board default),
    // so every creation surface — quick-add, agent tools — gets the format.
    let mut description = description;
    if !description.as_deref().is_some_and(|d| !d.trim().is_empty()) {
        let ctx = ResolveContext {
            explicit_id: None,
            agent_model: if is_agent { Some(actor.as_str()) } else { None },
            board_id: Some(&id),
        };
        match resolve_template(&state.pg, "ticket", &ctx).await {
            Ok(Some(t)) if !t.body.trim().is_empty() => description = Some(t.body),
            Ok(_) => {}
            Err(e) => return Ok(internal("[tasks] template resolve on create failed", e)),
        }
    }
    let input = NewTask {
        board_id: &id,
        title: &title,
        description: description.as_deref(),
        priority: priority.as_deref(),
        effort: effort.as_deref(),
        assignees: &assignees,
        due_date: due_date.as_deref(),
        start_date: start_date.as_deref(),
        color: color.as_deref(),
        estimated_hours,
        parent_id: parent_id.as_deref(),
        tags: &tags,
        created_by: &actor,
        status: status.as_deref(),
        // The door below files @mentions from the raw description.
        mention_text: raw_description.as_deref(),
        external_key: None,
        quiet: false,
    };
    let deps = talaria_tasks::TaskDeps::from_route(state.pg.clone(), state.redis().await.ok());
    let task = match create_task(&deps, &input).await {
        Ok(t) => t,
        Err(talaria_tasks::TaskError::Db(e)) => return Ok(internal("[tasks] create failed", e)),
        Err(e) => return Ok(e.into_response()),
    };
    // No inline index on the create path: the new ticket reaches the
    // activity brain through the opportunistic RAG sweep (maybe_rag_sweep,
    // at most 15 min behind, keyed on updated_at), so search lags until it
    // runs.
    //
    // A description born with an @mention notifies the board's audience
    // (`list_audience`: direct members and the owning team's) — same
    // contract as editing one in (tasks/{id} PUT). Template seeds carry no
    // mentions, so only author-written descriptions can fire this: the test
    // is the RAW body description, not the seeded one.
    if raw_description.as_deref().is_some_and(|d| d.contains('@')) {
        // sender: the agent by its label, the human by session name falling
        // back to the actor string.
        let (sender_id, sender_label) = if is_agent {
            (
                String::new(),
                talaria_api_facades::fleet::describe_agent(&actor).label,
            )
        } else {
            let u = session_user.as_ref();
            (
                u.map(|u| u.id.clone()).unwrap_or_default(),
                u.and_then(|u| u.name.clone())
                    .unwrap_or_else(|| actor.clone()),
            )
        };
        let pg = state.pg.clone();
        let notify = NotifyDeps::publishing(pg.clone(), state.redis().await.ok());
        let board_id = id.clone();
        let content = raw_description.clone().unwrap_or_default();
        let where_ = task.ticket_ref.clone().unwrap_or_else(|| "a ticket".into());
        let task_id = task.id.clone();
        let actor_model = actor.clone();
        tokio::spawn(async move {
            let Ok(members) = list_audience(&pg, &board_id).await else {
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
            let href = format!("/boards/{board_id}/{task_id}");
            // Each mentioned person's setting for the board decides.
            let opts = MentionOpts {
                entity: Some(talaria_notify::NotifyEntity::new(
                    talaria_notify::entity::TASK,
                    task_id.as_str(),
                )),
                ticket: Some(TicketScope::new(board_id.as_str(), task_id.as_str())),
                ..Default::default()
            };
            notify_mentions_with(
                &notify,
                &members,
                &MentionSender {
                    user_id: &sender_id,
                    label: &sender_label,
                    agent_model: is_agent.then_some(actor_model.as_str()),
                },
                &content,
                &where_,
                &href,
                &opts,
            )
            .await;
        });
    }
    Ok(Json(json!({ "task": task })).into_response())
}
