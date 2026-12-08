// Postgres — durable state (users, roles, per-agent access, conversations,
// messages). postgres.js (no native build). Migrations run once per statement
// ever (see schema_migrations below), under an advisory lock — eagerly at boot
// (server-entry.ts calls migrate()) and lazily on the first query thereafter.
// Cached on globalThis so HMR doesn't open a new pool each reload.

import { createHash } from 'node:crypto'
import postgres from 'postgres'
import { initSecretbox } from '../secretbox'

type Sql = ReturnType<typeof postgres>
const g = globalThis as unknown as {
  __talariaSql?: Sql
  __talariaMigrated?: Promise<MigrationResult>
  /** MIGRATIONS.length as of the last successful run — see `ensureMigrated`
   *  for why the count rides globalThis beside the promise. */
  __talariaMigrationCount?: number
}

function databaseUrl(): string {
  const url = process.env.DATABASE_URL
  if (!url) throw new Error('DATABASE_URL is not set')
  return url
}

/** The APPLICATION pool. Every request handler and every scheduled job runs on
 *  this one. `max` is env-tunable (TALARIA_UI_PG_POOL_MAX, default 20) so the
 *  UI's ceiling moves with the api's — the two pools share one postgres, and
 *  the sizing law lives in docker/compose.yml. `idle_timeout` lets the driver
 *  reap connections a quiet instance is not using — see runMigrations for why
 *  nothing may `reserve()` it. */
export function getSql(): Sql {
  if (!g.__talariaSql) {
    const max = Number.parseInt(process.env.TALARIA_UI_PG_POOL_MAX ?? '20', 10)
    g.__talariaSql = postgres(databaseUrl(), {
      max: Number.isFinite(max) && max > 0 ? max : 20,
      idle_timeout: 20,
      onnotice: () => {},
    })
  }
  return g.__talariaSql
}

// One statement per entry (postgres.js extended protocol is one-statement).
// APPEND-ONLY: a statement's index is its identity in schema_migrations, so new
// migrations go at the END — never inserted next to related ones. Editing or
// inserting mid-array trips the checksum check and the app refuses to boot.
// Each entry runs exactly once per database; DML here is a one-shot backfill,
// not a rule that re-asserts itself on every start.
//
// This array is THE migration channel — schema changes AND one-time data
// operations alike ship here as an appended statement and apply themselves at
// the next boot. Running psql by hand on a customer database is never part of
// a release: a repair that lived only in a shell history did not ship, and the
// next fresh install will not have it.
const MIGRATIONS: string[] = [
  `create table if not exists users (
     id uuid primary key default gen_random_uuid(),
     sub text unique not null,
     email text,
     name text,
     picture text,
     role text not null default 'member',
     created_at timestamptz not null default now(),
     last_seen_at timestamptz not null default now()
   )`,
  `create table if not exists user_agent_access (
     user_id uuid not null references users(id) on delete cascade,
     agent_model text not null,
     primary key (user_id, agent_model)
   )`,
  `create table if not exists conversations (
     id uuid primary key default gen_random_uuid(),
     user_id uuid not null references users(id) on delete cascade,
     agent_model text not null,
     title text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now(),
     archived boolean not null default false
   )`,
  `create index if not exists conversations_user_agent_idx
     on conversations(user_id, agent_model, updated_at desc)`,
  `create table if not exists messages (
     id uuid primary key default gen_random_uuid(),
     conversation_id uuid not null references conversations(id) on delete cascade,
     seq integer not null,
     role text not null,
     content text not null default '',
     reasoning text not null default '',
     tools jsonb not null default '[]',
     status text not null default 'complete',
     created_at timestamptz not null default now(),
     unique (conversation_id, seq)
   )`,
  `create index if not exists messages_conv_idx on messages(conversation_id, seq)`,
  // Fleet agent registry — the retired mission-control heartbeat's table.
  // Nothing reads or writes it any more: the heartbeat routes went in #566
  // and the last writers (the fleet-create delete and the personal-agent
  // rename) in the 2026-10-27 roll follow-up. It stays until the contract
  // migration that drops it, which by the expand-contract rule
  // (docs/UPDATES.md) ships at least one release after a release carrying
  // both: an app from before #566 still heartbeats into it during a drain.
  `create table if not exists fleet_agents (
     id uuid primary key default gen_random_uuid(),
     name text unique not null,
     role text not null default 'agent',
     status text not null default 'offline',
     last_seen timestamptz,
     last_activity text,
     framework text,
     capabilities jsonb not null default '[]',
     config jsonb not null default '{}',
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // Teams — a group of users that can collectively own/access boards.
  `create table if not exists teams (
     id uuid primary key default gen_random_uuid(),
     name text not null,
     created_by uuid references users(id) on delete set null,
     created_at timestamptz not null default now()
   )`,
  `create table if not exists team_members (
     team_id uuid not null references teams(id) on delete cascade,
     user_id uuid not null references users(id) on delete cascade,
     role text not null default 'member',
     created_at timestamptz not null default now(),
     primary key (team_id, user_id)
   )`,
  // Boards — user-owned kanban boards, shareable across the team.
  `create table if not exists boards (
     id uuid primary key default gen_random_uuid(),
     name text not null,
     owner_id uuid not null references users(id) on delete cascade,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // A board may belong to a team — all team members can access it.
  `alter table boards add column if not exists team_id uuid references teams(id) on delete set null`,
  // Membership = sharing. role: owner | editor | viewer.
  `create table if not exists board_members (
     board_id uuid not null references boards(id) on delete cascade,
     user_id uuid not null references users(id) on delete cascade,
     role text not null default 'editor',
     created_at timestamptz not null default now(),
     primary key (board_id, user_id)
   )`,
  // Task queue — Talaria's own (ripped from mission-control's tasks), scoped to a board.
  `create table if not exists tasks (
     id uuid primary key default gen_random_uuid(),
     board_id uuid not null references boards(id) on delete cascade,
     title text not null,
     description text,
     status text not null default 'inbox',
     priority text not null default 'medium',
     assigned_to text,
     created_by text not null default 'user',
     result text,
     tags jsonb not null default '[]',
     metadata jsonb not null default '{}',
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  `create index if not exists tasks_board_idx on tasks(board_id, status, updated_at desc)`,
  `create index if not exists tasks_assignee_idx on tasks(assigned_to)`,
  `alter table tasks add column if not exists due_date timestamptz`,
  // Threaded comments on a task (author is a user email or an agent name).
  `create table if not exists task_comments (
     id uuid primary key default gen_random_uuid(),
     task_id uuid not null references tasks(id) on delete cascade,
     author text not null,
     content text not null,
     parent_id uuid references task_comments(id) on delete set null,
     created_at timestamptz not null default now()
   )`,
  `create index if not exists task_comments_task_idx on task_comments(task_id, created_at)`,
  // Activity/audit log for a task (created, status change, assigned, comment, ).
  `create table if not exists task_activity (
     id uuid primary key default gen_random_uuid(),
     task_id uuid not null references tasks(id) on delete cascade,
     actor text not null,
     type text not null,
     description text not null,
     created_at timestamptz not null default now()
   )`,
  `create index if not exists task_activity_task_idx on task_activity(task_id, created_at desc)`,
  // Ticket refs (BOARD-12): a per-board prefix + monotonic counter.
  `alter table boards add column if not exists ticket_prefix text`,
  `alter table users add column if not exists allowed_manage_views text[] not null default '{}'`,
  `create table if not exists invites (
    id uuid primary key default gen_random_uuid(),
    email text not null,
    token text not null unique,
    invited_by text,
    created_at timestamptz not null default now(),
    expires_at timestamptz not null,
    accepted_at timestamptz,
    accepted_user_id uuid references users(id) on delete set null,
    revoked_at timestamptz
  )`,
  `create index if not exists invites_email_idx on invites(email)`,
  `create table if not exists app_data (
    app text not null,
    collection text not null,
    id uuid not null default gen_random_uuid(),
    data jsonb not null default '{}',
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    primary key (app, collection, id)
  )`,
  `create index if not exists app_data_updated_idx on app_data(app, collection, updated_at desc)`,
  `create table if not exists org_domains (
    id uuid primary key default gen_random_uuid(),
    domain text not null unique,
    verified boolean not null default false,
    verification_token text not null,
    added_by text,
    created_at timestamptz not null default now(),
    verified_at timestamptz
  )`,
  `create table if not exists mcp_servers (
    id uuid primary key default gen_random_uuid(),
    name text not null unique,
    label text not null,
    description text,
    url text not null,
    headers jsonb not null default '{}',
    timeout_secs int,
    enabled boolean not null default true,
    all_agents boolean not null default false,
    auth_mode text not null default 'org',
    tools jsonb not null default '[]',
    tools_refreshed_at timestamptz,
    created_by text,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
  )`,
  `alter table mcp_servers add column if not exists required_headers jsonb not null default '[]'`,
  `alter table mcp_servers add column if not exists builtin boolean not null default false`,
  `alter table mcp_servers add column if not exists oauth jsonb`,
  `alter table mcp_servers add column if not exists app_slug text`,
  `create table if not exists mcp_oauth_states (
    state text primary key,
    server_id uuid not null references mcp_servers(id) on delete cascade,
    subject text not null,
    verifier text not null,
    redirect_uri text not null,
    created_at timestamptz not null default now()
  )`,
  `create table if not exists mcp_oauth_tokens (
    server_id uuid not null references mcp_servers(id) on delete cascade,
    subject text not null,
    tokens_enc text not null,
    updated_at timestamptz not null default now(),
    primary key (server_id, subject)
  )`,
  `create table if not exists mcp_server_agents (
    server_id uuid not null references mcp_servers(id) on delete cascade,
    agent_model text not null,
    tools text[],
    primary key (server_id, agent_model)
  )`,
  `create table if not exists mcp_user_access (
    server_id uuid not null references mcp_servers(id) on delete cascade,
    user_id uuid not null references users(id) on delete cascade,
    allowed boolean not null default true,
    tools text[],
    primary key (server_id, user_id)
  )`,
  `create table if not exists mcp_user_credentials (
    server_id uuid not null references mcp_servers(id) on delete cascade,
    user_id uuid not null references users(id) on delete cascade,
    headers_enc text not null,
    updated_at timestamptz not null default now(),
    primary key (server_id, user_id)
  )`,
  `create table if not exists user_permissions (
    user_id uuid not null references users(id) on delete cascade,
    perm text not null,
    allowed boolean not null,
    created_at timestamptz not null default now(),
    primary key (user_id, perm)
  )`,
  `alter table boards add column if not exists ticket_seq integer not null default 0`,
  // Richer task fields (ripped from mission-control): ticket no, effort, the
  // agent's structured result (outcome/resolution/error), completion time.
  `alter table tasks add column if not exists ticket_no integer`,
  `alter table tasks add column if not exists estimated_hours numeric`,
  `alter table tasks add column if not exists actual_hours numeric`,
  `alter table tasks add column if not exists outcome text`,
  `alter table tasks add column if not exists resolution text`,
  `alter table tasks add column if not exists error_message text`,
  `alter table tasks add column if not exists completed_at timestamptz`,
  // Watchers — users/agents following a task for updates.
  `create table if not exists task_watchers (
     task_id uuid not null references tasks(id) on delete cascade,
     watcher text not null,
     created_at timestamptz not null default now(),
     primary key (task_id, watcher)
   )`,
  // Quality review / approval gate (agent → quality_review → human approves → done).
  `create table if not exists quality_reviews (
     id uuid primary key default gen_random_uuid(),
     task_id uuid not null references tasks(id) on delete cascade,
     reviewer text not null,
     status text not null,
     notes text,
     created_at timestamptz not null default now()
   )`,
  // Board-scoped agents — which fleet agents may be assigned on a board. Access
  // is either "allow all" (explicit flag) OR the specific board_agents list.
  `create table if not exists board_agents (
     board_id uuid not null references boards(id) on delete cascade,
     agent_model text not null,
     primary key (board_id, agent_model)
   )`,
  `alter table boards add column if not exists allow_all_agents boolean not null default false`,
  // Soft archive for boards and tickets — hidden from default views, restorable.
  `alter table boards add column if not exists archived_at timestamptz`,
  `alter table tasks add column if not exists archived_at timestamptz`,
  // Agent-appropriate effort (t-shirt size), multiple assignees, and dependencies.
  // Estimates in hours are silly for agents — dropped from the UI/API.
  `alter table tasks add column if not exists effort text`,
  `alter table tasks add column if not exists assignees jsonb not null default '[]'`,
  // Actual time is accumulated from agent iterations (not a manual estimate).
  // Future: attribute token spend + which LLM APIs were used per ticket.
  `alter table tasks add column if not exists time_spent_seconds bigint not null default 0`,
  // Backfill assignees from the old single assigned_to column (once).
  `update tasks set assignees = to_jsonb(array[assigned_to]) where assigned_to is not null and assignees = '[]'::jsonb`,
  // Ticket → ticket dependencies (task is blocked by depends_on_id).
  `create table if not exists task_dependencies (
     task_id uuid not null references tasks(id) on delete cascade,
     depends_on_id uuid not null references tasks(id) on delete cascade,
     created_at timestamptz not null default now(),
     primary key (task_id, depends_on_id)
   )`,
  // Group chat — Slack-style channels where humans and fleet agents are members.
  // msg_seq is a per-channel counter (like boards.ticket_seq): channels have
  // many concurrent writers, so max(seq)+1 would race.
  `create table if not exists channels (
     id uuid primary key default gen_random_uuid(),
     name text not null,
     topic text,
     created_by uuid references users(id) on delete set null,
     msg_seq integer not null default 0,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now(),
     archived_at timestamptz
   )`,
  `create table if not exists channel_members (
     channel_id uuid not null references channels(id) on delete cascade,
     user_id uuid not null references users(id) on delete cascade,
     role text not null default 'member',
     created_at timestamptz not null default now(),
     primary key (channel_id, user_id)
   )`,
  `create table if not exists channel_agents (
     channel_id uuid not null references channels(id) on delete cascade,
     agent_model text not null,
     primary key (channel_id, agent_model)
   )`,
  // author_type 'user' | 'agent'; author is the user's email/name or the agent model.
  `create table if not exists channel_messages (
     id uuid primary key default gen_random_uuid(),
     channel_id uuid not null references channels(id) on delete cascade,
     seq integer not null,
     author_type text not null,
     author text not null,
     content text not null default '',
     status text not null default 'complete',
     created_at timestamptz not null default now(),
     unique (channel_id, seq)
   )`,
  `create index if not exists channel_messages_idx on channel_messages(channel_id, seq)`,
  // Threads hang off a root message (a reply carries the root's id); edited_at
  // marks a message the author revised in place.
  `alter table channel_messages add column if not exists thread_root_id uuid references channel_messages(id) on delete cascade`,
  `alter table channel_messages add column if not exists edited_at timestamptz`,
  `create index if not exists channel_messages_thread_idx on channel_messages(thread_root_id) where thread_root_id is not null`,
  // Emoji reactions; actor is the user's email or the agent model.
  `create table if not exists channel_message_reactions (
    message_id uuid not null references channel_messages(id) on delete cascade,
    emoji text not null,
    actor text not null,
    actor_type text not null default 'user',
    created_at timestamptz not null default now(),
    primary key (message_id, emoji, actor)
  )`,
  // Notifications — user-facing inbox (mentions today; more kinds later).
  `create table if not exists notifications (
     id uuid primary key default gen_random_uuid(),
     user_id uuid not null references users(id) on delete cascade,
     kind text not null,
     title text not null,
     body text not null default '',
     href text not null default '',
     read_at timestamptz,
     created_at timestamptz not null default now()
   )`,
  `create index if not exists notifications_user_idx on notifications(user_id, created_at desc)`,
  // Token ledger — one row per completed agent generation (1:1 chat or channel
  // reply). Real counts when the gateway reports usage; char-based estimates
  // (flagged) otherwise. Future: cost attribution per ticket / per LLM API.
  `create table if not exists usage_events (
     id uuid primary key default gen_random_uuid(),
     agent_model text not null,
     source text not null,
     ref_id uuid,
     prompt_tokens integer not null default 0,
     completion_tokens integer not null default 0,
     estimated boolean not null default false,
     created_at timestamptz not null default now()
   )`,
  `create index if not exists usage_events_agent_idx on usage_events(agent_model, created_at desc)`,
  `create index if not exists usage_events_created_idx on usage_events(created_at desc)`,
  // ── Agent harness: Talaria as the single source of truth for the fleet ──────
  // LLM endpoint registry — the model backends agents draw from. class drives
  // the local-vs-cloud ledger split; api_key_env names the env var (never the key).
  `create table if not exists llm_endpoints (
     id uuid primary key default gen_random_uuid(),
     name text unique not null,
     provider text not null,
     base_url text,
     class text not null default 'cloud',
     api_key_env text,
     context_length integer,
     price_in_per_mtok numeric,
     price_out_per_mtok numeric,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // Agent definitions — one row per agent identity. `managed` flips true once
  // Talaria renders + orchestrates the agent (Phase B); imported-only until then.
  `create table if not exists agent_defs (
     id uuid primary key default gen_random_uuid(),
     slug text unique not null,
     department text not null,
     model text unique not null,
     display_name text not null,
     enabled boolean not null default true,
     managed boolean not null default false,
     current_version integer not null default 0,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // agent_defs is the registry of record: drop 1:1 chat grants for models that
  // are no longer defined.
  `delete from user_agent_access where not exists (select 1 from agent_defs d where d.model = agent_model)`,
  // Local-vs-cloud attribution on the token ledger: which upstream model class
  // served the generation (from the agent's main endpoint at generation time).
  `alter table usage_events add column if not exists endpoint_class text`,
  `alter table usage_events add column if not exists llm_model text`,
  // 'imported' agents reuse the legacy stack's volumes/service chassis;
  // 'created' agents get fresh talaria-fleet volumes + a templated chassis.
  `alter table agent_defs add column if not exists source text not null default 'imported'`,
  // Curated model catalog per endpoint — what the agent editor's picker offers.
  `alter table llm_endpoints add column if not exists models jsonb not null default '[]'`,
  // Immutable version payloads — soul + structured config (main model, aliases,
  // fallbacks, toolsets, mcp servers, plugins, and the full raw config for
  // faithful rendering). Every edit is a new version: diffable, revertible.
  `create table if not exists agent_versions (
     id uuid primary key default gen_random_uuid(),
     agent_id uuid not null references agent_defs(id) on delete cascade,
     version integer not null,
     soul text not null default '',
     config jsonb not null default '{}',
     note text,
     created_by text,
     created_at timestamptz not null default now(),
     unique (agent_id, version)
   )`,
  // Backfill ledger attribution for rows recorded before endpoint_class
  // existed: they were all main-model turns, so the agent's current main
  // endpoint is historically accurate. No-op once attributed.
  `update usage_events u
   set endpoint_class = e.class, llm_model = (v.config->'main'->>'model')
   from agent_defs d
   join agent_versions v on v.agent_id = d.id and v.version = d.current_version
   join llm_endpoints e on e.name = (v.config->'main'->>'endpoint')
   where u.endpoint_class is null and u.agent_model = d.model`,
  // Auto-fetched prices (OpenRouter public catalog) - separate from user
  // overrides so a refresh never clobbers a hand-set rate.
  `alter table llm_endpoints add column if not exists auto_prices jsonb not null default '{}'`,
  // Pricing: per-model $/MTok overrides on the endpoint ({model: {in, out}});
  // endpoint-level price_in/out stay as the fallback. Cost is computed at read
  // time, so price edits reprice history automatically.
  `alter table llm_endpoints add column if not exists model_prices jsonb not null default '{}'`,
  // The serving ENDPOINT name per generation - exact price lookup.
  `alter table usage_events add column if not exists endpoint text`,
  // Backfill endpoint by matching the recorded llm_model across the agent's
  // current main + alias targets. No-op once set.
  `update usage_events u set endpoint = t.ep
   from (
     select d.model as agent_model, x.model as llm_model, x.endpoint as ep
     from agent_defs d
     join agent_versions v on v.agent_id = d.id and v.version = d.current_version
     cross join lateral (
       select v.config->'main'->>'model' as model, v.config->'main'->>'endpoint' as endpoint
       union all
       select a->>'model', a->>'endpoint' from jsonb_array_elements(coalesce(v.config->'aliases','[]'::jsonb)) a
     ) x
   ) t
   where u.endpoint is null and u.agent_model = t.agent_model and u.llm_model = t.llm_model`,
  // Per-ticket token spend: the ticket a metered row was spent working on.
  // (Agents once self-reported here through MCP log_usage; that tool is gone.)
  `alter table usage_events add column if not exists task_id uuid`,
  `create index if not exists usage_events_task_idx on usage_events(task_id) where task_id is not null`,
  // ── Talaria LLM gateway: one org endpoint over the whole model stack ────────
  // Per-user API keys (sha256 of the secret; plaintext shown exactly once).
  `create table if not exists llm_api_keys (
     id uuid primary key default gen_random_uuid(),
     user_id uuid not null references users(id) on delete cascade,
     name text not null,
     key_hash text unique not null,
     prefix text not null,
     created_at timestamptz not null default now(),
     last_used_at timestamptz,
     revoked_at timestamptz
   )`,
  // Who may mint keys (admins always may; this grants others).
  `alter table users add column if not exists can_mint_keys boolean not null default false`,
  // Carry the flag into the permission catalog, which superseded it.
  `insert into user_permissions (user_id, perm, allowed)
     select id, 'models.mint-keys', true from users where can_mint_keys
     on conflict (user_id, perm) do nothing`,
  // Extra request-body defaults deep-merged into every outbound call to this
  // endpoint (e.g. OpenRouter's provider allowlist / data_collection deny).
  `alter table llm_endpoints add column if not exists request_defaults jsonb not null default '{}'`,
  // ── Version history for agent internals (skills + memory) ───────────────────
  // Uniform snapshot store: kind ∈ {skill, memory}; owner_key is "<owner>/<name>"
  // for a skill or the agent def id for memory. One row per saved revision.
  `create table if not exists internal_versions (
     id uuid primary key default gen_random_uuid(),
     kind text not null,
     owner_key text not null,
     content text not null,
     created_by text,
     created_at timestamptz not null default now()
   )`,
  `create index if not exists internal_versions_idx on internal_versions(kind, owner_key, created_at desc)`,
  // A human-readable role/title per agent (e.g. "Support Lead"), shown on the
  // roster and editable in the manage modal. Distinct from `department` (the
  // routing/mount key) and `display_name` (the person-name).
  `alter table agent_defs add column if not exists role text`,
  // ── Attachments: uploaded files referenced by chat/channel messages ─────────
  `create table if not exists uploads (
     id uuid primary key default gen_random_uuid(),
     filename text not null,
     mime text not null,
     size integer not null,
     path text not null,
     uploaded_by uuid references users(id) on delete set null,
     created_at timestamptz not null default now()
   )`,
  // Attachment metadata carried on a message ([{id, filename, mime, size}]).
  `alter table messages add column if not exists attachments jsonb not null default '[]'`,
  `alter table channel_messages add column if not exists attachments jsonb not null default '[]'`,
  // Personal assistants: an agent owned by one user (their own Hermes agent),
  // spun up from the dashboard. Null = a shared fleet agent.
  `alter table agent_defs add column if not exists owner_user_id uuid references users(id) on delete set null`,
  // Per-view access: nav routes a member may NOT reach (deny list; empty = all
  // views, the open default). Admins are never restricted.
  `alter table users add column if not exists denied_views text[] not null default '{}'`,
  // ── Audit trail + app settings ──────────────────────────────────────────────
  // A real audit log: who did what to which target, with before/after state.
  `create table if not exists audit_log (
     id uuid primary key default gen_random_uuid(),
     actor text not null,
     action text not null,
     target_type text not null,
     target_id text,
     target_label text,
     before jsonb,
     after jsonb,
     created_at timestamptz not null default now()
   )`,
  `create index if not exists audit_log_created_idx on audit_log(created_at desc)`,
  `create index if not exists audit_log_target_idx on audit_log(target_type, target_id)`,
  // Key/value app settings (admin-editable). Audit retention lives here.
  `create table if not exists app_settings (
     key text primary key,
     value jsonb not null,
     updated_at timestamptz not null default now()
   )`,
  // ── Retrieval (RAG) registry ────────────────────────────────────────────────
  // Talaria owns retrieval as a registry of collections. kind: 'activity' (the
  // auto ambient workspace index) | 'org-kb' (the auto curated knowledgebase) |
  // 'custom' (admin/user-created, e.g. departmental). Each maps to one Qdrant
  // collection. auto collections can't be deleted.
  `create table if not exists rag_collections (
     id uuid primary key default gen_random_uuid(),
     name text not null,
     kind text not null,
     qdrant_name text unique not null,
     description text,
     auto boolean not null default false,
     embed_dim integer,
     created_by text,
     created_at timestamptz not null default now()
   )`,
  // Who a collection is bound to. principal_type: 'all' (everyone) | 'user' |
  // 'agent'. principal_id null when 'all'. A collection can have many bindings
  // (sets of users/agents = departmental knowledge).
  `create table if not exists rag_collection_access (
     collection_id uuid not null references rag_collections(id) on delete cascade,
     principal_type text not null,
     principal_id text,
     unique (collection_id, principal_type, principal_id)
   )`,
  // Index bookkeeping: what's been embedded into which collection, so re-index
  // is idempotent and deletes propagate. A source doc becomes many chunk points;
  // point_ids holds their Qdrant ids, content_hash gates re-embedding.
  `create table if not exists rag_points (
     id uuid primary key default gen_random_uuid(),
     collection_id uuid not null references rag_collections(id) on delete cascade,
     source_type text not null,
     source_id text not null,
     point_ids jsonb not null default '[]',
     content_hash text not null,
     updated_at timestamptz not null default now(),
     unique (collection_id, source_type, source_id)
   )`,
  // ── Knowledgebase (Outline-style markdown drive) ────────────────────────────
  // Spaces group docs; docs nest via parent_id. kind: 'human' (freeform) |
  // 'agent' (OKF-structured for machine consumption). visibility: private
  // (creator) | org (all members) | public (anyone via the public route).
  // official docs are indexed into the org-kb RAG collection.
  `create table if not exists kb_spaces (
     id uuid primary key default gen_random_uuid(),
     name text not null,
     description text,
     icon text,
     created_by text,
     created_at timestamptz not null default now()
   )`,
  `create table if not exists kb_docs (
     id uuid primary key default gen_random_uuid(),
     space_id uuid not null references kb_spaces(id) on delete cascade,
     parent_id uuid references kb_docs(id) on delete set null,
     title text not null default 'Untitled',
     body text not null default '',
     kind text not null default 'human',
     official boolean not null default false,
     visibility text not null default 'org',
     public_slug text unique,
     sort integer not null default 0,
     created_by text,
     updated_by text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  `create index if not exists kb_docs_space_idx on kb_docs(space_id, parent_id, sort)`,
  // A space's OKF concept doc — the machine-readable summary of the space,
  // kept as a normal (hidden) doc so the Librarian edits it like any other.
  `alter table kb_spaces add column if not exists okf_doc_id uuid references kb_docs(id) on delete set null`,
  // Hidden agent-facing OKF body on a doc. Only a space's OKF doc is truly
  // 'agent' kind; everything else that predates the split is human.
  `alter table kb_docs add column if not exists okf text`,
  `update kb_docs set kind='human' where kind='agent' and id not in (select okf_doc_id from kb_spaces where okf_doc_id is not null)`,
  // Inline comments on a doc — threaded, optionally anchored to a quote.
  `create table if not exists kb_comments (
    id uuid primary key default gen_random_uuid(),
    doc_id uuid not null references kb_docs(id) on delete cascade,
    parent_id uuid references kb_comments(id) on delete cascade,
    author_user_id uuid references users(id) on delete set null,
    author text not null,
    quote text,
    content text not null,
    resolved boolean not null default false,
    created_at timestamptz not null default now()
  )`,
  `create index if not exists kb_comments_doc_idx on kb_comments(doc_id, created_at)`,
  // Outline-parity: per-doc emoji icon, and a full-text search index over
  // title + body so the knowledgebase is searchable at scale.
  `alter table kb_docs add column if not exists icon text`,
  `create index if not exists kb_docs_fts_idx on kb_docs using gin (
     to_tsvector('english', coalesce(title,'') || ' ' || coalesce(body,'')))`,
  // Spaces double as top-level documents: an editable overview body. And docs
  // carry their owner's user id so private docs can route to a personal RAG.
  `alter table kb_spaces add column if not exists body text not null default ''`,
  `alter table kb_docs add column if not exists owner_user_id uuid references users(id) on delete set null`,
  // Personal RAG collections belong to a user (created with their assistant).
  `alter table rag_collections add column if not exists owner_user_id uuid references users(id) on delete cascade`,
  // Permissions: folders (spaces) get the same read-visibility model as docs,
  // and both docs and folders get an edit policy. edit_policy ∈
  //   'owner'      — only the owner may edit
  //   'org'        — any member who can read may edit (agents still need a grant)
  //   'restricted' — the owner + an explicit editor list (users and/or agents)
  `alter table kb_spaces add column if not exists owner_user_id uuid references users(id) on delete set null`,
  `alter table kb_spaces add column if not exists visibility text not null default 'org'`,
  `alter table kb_spaces add column if not exists public_slug text unique`,
  `alter table kb_spaces add column if not exists edit_policy text not null default 'org'`,
  `alter table kb_docs add column if not exists edit_policy text not null default 'org'`,
  // The explicit editor grants for a doc or space (used when edit_policy =
  // 'restricted'). principal_type ∈ 'user' | 'agent'.
  `create table if not exists kb_editors (
     item_type text not null,
     item_id uuid not null,
     principal_type text not null,
     principal_id text not null,
     primary key (item_type, item_id, principal_type, principal_id)
   )`,
  `create index if not exists kb_editors_item_idx on kb_editors(item_type, item_id)`,
  // Each grant now carries a role: 'viewer' (can see) or 'editor' (can see +
  // edit). Existing rows were all editors.
  `alter table kb_editors add column if not exists role text not null default 'editor'`,
  // Docs inherit their audience (visibility / edit policy / grants) from their
  // folder unless individually customized. The creator always keeps ownership.
  `alter table kb_docs add column if not exists perms_inherited boolean not null default true`,
  // Artifacts — versioned work products (doc/sheet/microsite/file) with their
  // own hosting, sharing (reusing kb_editors with item_type='artifact' + the
  // same visibility/edit-policy model), and versioning (internal_versions kind
  // 'artifact'). Promoting one to "official" mirrors it into the knowledgebase.
  `create table if not exists artifacts (
     id uuid primary key default gen_random_uuid(),
     kind text not null default 'doc',
     title text not null default 'Untitled',
     icon text,
     body text not null default '',
     content_type text,
     storage_ref text,
     visibility text not null default 'private',
     edit_policy text not null default 'owner',
     public_slug text unique,
     official boolean not null default false,
     kb_doc_id uuid references kb_docs(id) on delete set null,
     owner_user_id uuid references users(id) on delete set null,
     created_by text,
     updated_by text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  `create index if not exists artifacts_owner_idx on artifacts(owner_user_id)`,
  // An artifact can be attached to anything (a KB doc/folder, a ticket, a
  // channel, ). target_type namespaces the id.
  `create table if not exists artifact_links (
     artifact_id uuid not null references artifacts(id) on delete cascade,
     target_type text not null,
     target_id text not null,
     created_by text,
     created_at timestamptz not null default now(),
     primary key (artifact_id, target_type, target_id)
   )`,
  `create index if not exists artifact_links_target_idx on artifact_links(target_type, target_id)`,
  // Organize artifacts into a nestable folder tree (org-wide organizational
  // containers; artifacts inside stay gated by their own sharing).
  `create table if not exists artifact_folders (
     id uuid primary key default gen_random_uuid(),
     name text not null default 'Untitled',
     icon text,
     parent_id uuid references artifact_folders(id) on delete set null,
     created_by text,
     created_at timestamptz not null default now()
   )`,
  `alter table artifacts add column if not exists folder_id uuid references artifact_folders(id) on delete set null`,
  `create index if not exists artifacts_folder_idx on artifacts(folder_id)`,
  // Preferred model for AI drafting (muse) — a gateway model id, e.g.
  // "pl-main" or "anthropic/claude-sonnet-5". Null = the server default.
  `alter table users add column if not exists preferred_model text`,
  // Per-agent secrets, configured in the UI and stored ENCRYPTED (secretbox).
  // Materialized only at render time into the agent's env file — no hand
  // edits to fleet/.env required for per-agent credentials.
  `create table if not exists agent_secrets (
     agent_id uuid not null references agent_defs(id) on delete cascade,
     name text not null,
     value_enc text not null,
     updated_by text,
     updated_at timestamptz not null default now(),
     primary key (agent_id, name)
   )`,

  // Per-user Google (Workspace) connection for Drive/Docs. Tokens are stored
  // ENCRYPTED (see server/secretbox.ts) — refresh_token is a live credential, not
  // an env-var name. One row per user; connecting again replaces it.
  `create table if not exists google_connections (
     user_id uuid primary key references users(id) on delete cascade,
     google_sub text not null,
     email text,
     scope text not null default '',
     refresh_token_enc text,
     access_token_enc text,
     access_expires_at timestamptz,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // Where an artifact has been mirrored into the owner's Google Drive.
  `alter table artifacts add column if not exists google_file_id text`,
  `alter table artifacts add column if not exists google_file_url text`,

  // A single SHARED org-wide Google connection (admin-configured). General
  // fleet agents (no human owner) act as this identity for Drive/Docs; personal
  // assistants act as their own owner. Singleton: id is pinned to 1.
  `create table if not exists google_org_connection (
     id integer primary key default 1 check (id = 1),
     google_sub text not null,
     email text,
     scope text not null default '',
     refresh_token_enc text,
     access_token_enc text,
     access_expires_at timestamptz,
     connected_by uuid references users(id) on delete set null,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,

  // Outbound Google actions an agent DRAFTED that need human sign-off before they
  // go out (send email, create a calendar event). The owner approves; on approval
  // it executes as the owner's Google. Reads + drafts are free; sends are gated.
  `create table if not exists google_pending_actions (
     id uuid primary key default gen_random_uuid(),
     kind text not null,
     payload jsonb not null,
     summary text,
     agent_model text,
     owner_user_id uuid references users(id) on delete cascade,
     status text not null default 'pending',
     result jsonb,
     created_at timestamptz not null default now(),
     decided_at timestamptz,
     decided_by uuid references users(id) on delete set null
   )`,
  `create index if not exists google_pending_owner_idx on google_pending_actions(owner_user_id, status)`,
  // Org-scoped pending actions (drafted by a general agent for the shared org
  // Google account) have no owner — an admin approves them instead.
  `alter table google_pending_actions add column if not exists is_org boolean not null default false`,
  `create index if not exists google_pending_org_idx on google_pending_actions(is_org, status)`,

  // Where the org account's agents build. drive_folder_id → a Shared Drive (or
  // folder) so org files are team-owned; calendar_id → the calendar org events
  // land on (default 'primary'); send_as → a verified send-as alias for org mail.
  `alter table google_org_connection add column if not exists drive_folder_id text`,
  `alter table google_org_connection add column if not exists calendar_id text`,
  `alter table google_org_connection add column if not exists send_as text`,

  // Automated QA judge verdicts on a ticket at the quality-review gate. Advisory:
  // the judge reviews agent-reported work and posts a verdict + issues; the human
  // still decides. verdict: pass | revise | escalate.
  `create table if not exists judge_reviews (
     id uuid primary key default gen_random_uuid(),
     task_id uuid not null references tasks(id) on delete cascade,
     model text,
     verdict text not null,
     summary text not null default '',
     issues jsonb not null default '[]',
     created_at timestamptz not null default now()
   )`,
  `create index if not exists judge_reviews_task_idx on judge_reviews(task_id, created_at desc)`,
  // Per-board judge mode: inherit (global default) | off | advisory. (Enforcing
  // revision-loop is a planned mode; advisory ships first.)
  `alter table boards add column if not exists judge_mode text not null default 'inherit'`,

  // Confab-guard findings — structural checks on model output at the gateway
  // (see server/guardrails.ts). Observe-mode records here without touching the
  // model's output or context.
  `create table if not exists guard_findings (
     id uuid primary key default gen_random_uuid(),
     caller text,
     model text,
     endpoint text,
     mode text not null default 'observe',
     check_type text not null,
     severity text not null default 'medium',
     message text not null default '',
     snippet text not null default '',
     created_at timestamptz not null default now()
   )`,
  `create index if not exists guard_findings_recent_idx on guard_findings(created_at desc)`,
  `alter table guard_findings add column if not exists confidence real not null default 0.5`,
  // Provider API keys, encrypted at rest (secretbox) — the durable, secure store.
  // api_key_env stays as an optional ops override; keys no longer live in configs.
  `alter table llm_endpoints add column if not exists api_key_cipher text`,
  // Envelope encryption: the wrapped data-encryption key(s). One active row; old
  // versions kept for audit. The DEK is never stored unwrapped.
  `create table if not exists secret_keys (
     version int primary key,
     wrapped_dek text not null,
     active boolean not null default true,
     created_at timestamptz not null default now()
   )`,
  // Stable host port per agent, so the app (on the host) reaches each agent's
  // persona gateway directly — no separate bridge/multiplexer container.
  `alter table agent_defs add column if not exists gateway_port int`,
  // Conversation kind — 'chat' (default) or 'plan' (the planning surface).
  `alter table conversations add column if not exists kind text not null default 'chat'`,
  // Ticket/plan templates — an org-wide library of markdown skeletons + prompt
  // guidance. Tickets and plan docs stay markdown; the skeleton IS the schema.
  `create table if not exists templates (
     id uuid primary key default gen_random_uuid(),
     name text not null,
     kind text not null,
     body text not null default '',
     guidance text not null default '',
     created_by text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // Which templates a board uses (and its default). Kind 'ticket' bindings only.
  `create table if not exists board_templates (
     board_id uuid not null references boards(id) on delete cascade,
     template_id uuid not null references templates(id) on delete cascade,
     is_default boolean not null default false,
     primary key (board_id, template_id)
   )`,
  // Agent template overrides — "this agent always writes eng tickets". Part of
  // the resolve chain: explicit pick → agent binding → board default → none.
  `alter table agent_defs add column if not exists ticket_template_id uuid references templates(id) on delete set null`,
  `alter table agent_defs add column if not exists plan_template_id uuid references templates(id) on delete set null`,
  // Model blurbs, rewritten once in the org's voice (task-oriented one-liners
  // for pickers) and cached here; new models get theirs on the next sweep.
  `create table if not exists model_blurbs (
     model_id text primary key,
     blurb text not null,
     created_at timestamptz not null default now()
   )`,
  // Rolling replacement: each managed agent runs in one of two compose slots
  // ('a' → agent-<dept>, 'b' → agent-<dept>-b). A roll brings the other slot up
  // on a fresh port, cuts the manifest over after health, then retires the old
  // container — identity/config changes never take an agent away mid-reply.
  `alter table agent_defs add column if not exists active_slot text not null default 'a'`,
  // Comms unification: channels carry a kind — 'channel' (persistent, ambient),
  // 'group' (a Relay: named ad-hoc gathering that concludes and archives), or
  // 'dm' (human↔human direct messages). DMs dedupe on the sorted user-id pair.
  `alter table channels add column if not exists kind text not null default 'channel'`,
  `alter table channels add column if not exists dm_key text`,
  `create unique index if not exists channels_dm_key_idx on channels(dm_key) where dm_key is not null`,
  // Elevated personal assistants: an admin can promote an admin's assistant to
  // org-wide view/edit (all boards, all non-DM channels, implicit editor on
  // non-private KB/artifacts). Only effective while the owner is an admin.
  `alter table agent_defs add column if not exists elevated boolean not null default false`,
  // Per-member read cursor → unread badges in the Comms sidebar.
  `alter table channel_members add column if not exists last_read_seq integer not null default 0`,
  // Multiplayer plans: collaborators on a plan conversation (the owner stays
  // conversations.user_id). Chats remain strictly private — members are only
  // ever consulted for kind='plan'.
  `create table if not exists conversation_members (
     conversation_id uuid not null references conversations(id) on delete cascade,
     user_id uuid not null references users(id) on delete cascade,
     created_at timestamptz not null default now(),
     primary key (conversation_id, user_id)
   )`,
  // Who wrote a user turn — multiplayer plans need voices told apart.
  `alter table messages add column if not exists author_user_id uuid references users(id) on delete set null`,
  // Research runs: cited research pipelines (Recon / Brief / Expedition). The
  // report itself is a doc artifact; sources carry the [n] citation registry.
  `create table if not exists research_runs (
     id uuid primary key default gen_random_uuid(),
     owner_user_id uuid references users(id) on delete set null,
     requested_by text not null,
     agent_model text not null,
     mode text not null,
     question text not null,
     status text not null default 'queued',
     phase text,
     artifact_id uuid references artifacts(id) on delete set null,
     error text,
     stats jsonb not null default '{}',
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now(),
     completed_at timestamptz
   )`,
  `create index if not exists research_runs_created_idx on research_runs(created_at desc)`,
  // A generated short title for the run; the UI shows the raw question until
  // it lands.
  `alter table research_runs add column if not exists title text`,
  `create table if not exists research_sources (
     id uuid primary key default gen_random_uuid(),
     run_id uuid not null references research_runs(id) on delete cascade,
     idx integer not null,
     url text not null,
     title text,
     snippet text,
     created_at timestamptz not null default now(),
     unique (run_id, idx)
   )`,
  // RAG curation: a KB space can feed a specific brain (custom collection) —
  // every non-private doc in the space indexes there instead of the org brain.
  `alter table kb_spaces add column if not exists rag_collection_id uuid references rag_collections(id) on delete set null`,
  // Per-doc routing override: 'auto' (space binding / org rules), 'none'
  // (never index), or a collection uuid (explicit brain assignment).
  `alter table kb_docs add column if not exists rag_routing text not null default 'auto'`,
  // The same control on artifacts: 'auto' (plan/research activity flows +
  // officialize pipeline), 'none', or an explicit brain.
  `alter table artifacts add column if not exists rag_routing text not null default 'auto'`,
  // Confab-guard findings pinned to the reply they flagged (annotate/strict
  // modes). Metadata only — rendered as a caveat in the UI, never part of the
  // content column, so transcripts rebuilt from content stay uncontaminated.
  `alter table messages add column if not exists guard jsonb`,
  `alter table channel_messages add column if not exists guard jsonb`,
  // Retrieval schema generation: 1 = legacy unnamed dense vector; 2 = hybrid
  // (named dense + IDF sparse). The guided reindex upgrades collections in place.
  `alter table rag_collections add column if not exists schema_version integer not null default 1`,
  // Ticket attachments: same shape as message attachments (uploads + ref chips).
  `alter table tasks add column if not exists attachments jsonb not null default '[]'`,
  // Sub-tasks: one level deep (a parent cannot itself be a child — enforced in
  // code). Deleting a parent releases its children back to top level.
  `alter table tasks add column if not exists parent_id uuid references tasks(id) on delete set null`,
  `create index if not exists tasks_parent_idx on tasks(parent_id)`,
  // Gantt scheduling: optional start (bars run start → due).
  `alter table tasks add column if not exists start_date timestamptz`,
  // Ticket color-coding (palette key; null = status/priority defaults).
  `alter table tasks add column if not exists color text`,
  // Task workflows — task-classified hooks: when an agent picks up a ticket
  // that MATCHES (labels / boards / title keywords), the workflow rides along
  // with the work: skills (Hermes skills that ARE the flow), declared
  // toolkits (MCP servers / tool subsets the work expects), and a reserved
  // env block for sandbox profiles (the future custom-runtime layer).
  `create table if not exists task_workflows (
    id uuid primary key default gen_random_uuid(),
    name text not null,
    description text not null default '',
    enabled boolean not null default true,
    match jsonb not null default '{}',
    skills jsonb not null default '[]',
    toolkits jsonb not null default '[]',
    env jsonb not null default '{}',
    position int not null default 0,
    created_by text,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
  )`,
  // Workflows bind to Hermes SKILLS (the flow content lives in the skill
  // library the agents already mount) — no freeform instruction prose here.
  `alter table task_workflows add column if not exists skills jsonb not null default '[]'`,
  `alter table task_workflows drop column if exists instructions`,
  // Capability gaps — the honesty loop. An agent that genuinely can't do
  // assigned work properly reports the gap ONCE per work-shape (signature);
  // repeats only bump seen_count (frequency = ranking, never re-notification).
  // The Studio's Suggested queue turns open gaps into skill/workflow drafts.
  // Workbench runtime profiles — the role-agnostic sandbox methodology.
  // A profile is a chassis overlay: image + env + mounts + the harnesses it
  // preinstalls, plus autoAttach fit rules (departments/roles/toolkits) and
  // room for the later phases (creds scoping, toolkit, effort routing) in
  // config. 'dev' ships seeded; designer/data/marketing ride the same table.
  `create table if not exists workbench_profiles (
    slug text primary key,
    name text not null,
    description text not null default '',
    image text not null default '',
    env jsonb not null default '{}',
    mounts jsonb not null default '[]',
    harnesses jsonb not null default '[]',
    auto_attach jsonb not null default '{}',
    config jsonb not null default '{}',
    enabled boolean not null default true,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
  )`,
  // Per-agent workbench control — THE simple setting: off | auto | on.
  `alter table agent_defs add column if not exists workbench text not null default 'auto'`,
  `alter table agent_defs add column if not exists workbench_profile text`,
  // Per-agent harness pick (null = profile default) and per-agent
  // effort→model overrides ({light,standard,heavy}; unset keys fall back to
  // the global Workbench model roles).
  `alter table agent_defs add column if not exists workbench_harness text`,
  `alter table agent_defs add column if not exists workbench_models jsonb not null default '{}'`,
  // Workbench repo grants — explicit per-agent GitHub repo access, like MCP
  // assignment: connecting GitHub grants nothing until an admin grants repos.
  `create table if not exists workbench_repos (
    agent_id uuid not null references agent_defs(id) on delete cascade,
    repo text not null,
    created_at timestamptz not null default now(),
    primary key (agent_id, repo)
  )`,
  // Workbench jobs — the platform-owned execution lifecycle. One row per
  // start_job: the branch is Talaria's (cut via API at start), the PR opens
  // at finish with the templated ticket-linked body. Agents never touch
  // origin outside this flow.
  `create table if not exists workbench_jobs (
    id uuid primary key default gen_random_uuid(),
    agent_id uuid not null references agent_defs(id) on delete cascade,
    agent_model text not null,
    task_id uuid references tasks(id) on delete set null,
    repo text not null,
    branch text not null,
    effort text not null default 'standard',
    plan text not null default '',
    status text not null default 'started',
    pr_url text,
    summary text not null default '',
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
  )`,
  // Per-repo git flow: which branch PRs target (null = the repo's default)
  // and an optional TESTING branch features can be merged into for
  // integration testing before the PR merges. Org-level — a repo's flow is
  // the repo's flow, not per agent.
  `create table if not exists workbench_repo_flow (
    repo text primary key,
    base_branch text,
    testing_branch text,
    updated_at timestamptz not null default now()
  )`,
  `alter table workbench_jobs add column if not exists merged_testing_at timestamptz`,
  // Admin-registered custom workbench harnesses (declarative JSON matching
  // the SDK HarnessDefinition — no code). Merged over builtin + app-shipped
  // definitions by slug.
  `create table if not exists workbench_harness_defs (
    slug text primary key,
    definition jsonb not null,
    enabled boolean not null default true,
    created_by text,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
  )`,
  // Agent repo-creation requests — agents propose, humans ratify. Approval
  // creates the repo via the App (needs org Administration permission),
  // auto-grants it to the requester, and audits everything.
  `create table if not exists workbench_repo_requests (
    id uuid primary key default gen_random_uuid(),
    agent_id uuid not null references agent_defs(id) on delete cascade,
    agent_model text not null,
    org text not null,
    name text not null,
    description text not null default '',
    why text not null default '',
    task_id uuid references tasks(id) on delete set null,
    status text not null default 'pending',
    decided_by text,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
  )`,
  // Persistent skill summaries — one generated line per skill, keyed to a
  // hash of its SKILL.md so it only regenerates when the content changes.
  `create table if not exists skill_summaries (
    owner text not null,
    name text not null,
    hash text not null,
    summary text not null,
    updated_at timestamptz not null default now(),
    primary key (owner, name)
  )`,
  `create table if not exists capability_gaps (
    id uuid primary key default gen_random_uuid(),
    signature text not null unique,
    kind text not null,
    board_id uuid references boards(id) on delete set null,
    agent_model text not null,
    missing text not null,
    needs text not null default '',
    example_task_id uuid references tasks(id) on delete set null,
    seen_count int not null default 1,
    status text not null default 'open',
    created_at timestamptz not null default now(),
    last_seen timestamptz not null default now()
  )`,
  // Custom board statuses. category carries the workflow semantics: open
  // (intake), active (working), review (the agent-review catch), done
  // (terminal). agent_start marks columns that constitute assignment approval
  // for agents (the pickup columns work dispatch starts sessions from).
  // BLOCKED is a system status — always
  // present, never stored here. No rows = the shipped default set.
  `create table if not exists board_statuses (
    id uuid primary key default gen_random_uuid(),
    board_id uuid not null references boards(id) on delete cascade,
    key text not null,
    label text not null,
    color text not null default 'slate',
    category text not null default 'active',
    agent_start boolean not null default false,
    position int not null default 0,
    created_at timestamptz not null default now(),
    unique (board_id, key)
  )`,
  // First-class board labels: named + colored, scoped to a board. Task.tags
  // stays a string array of label NAMES (existing data keeps working); the
  // registry makes them colorable and manageable. Backfilled from live tags.
  `create table if not exists board_labels (
    id uuid primary key default gen_random_uuid(),
    board_id uuid not null references boards(id) on delete cascade,
    name text not null,
    color text not null default 'slate',
    position int not null default 0,
    created_at timestamptz not null default now(),
    unique (board_id, name)
  )`,
  `insert into board_labels (board_id, name)
    select distinct t.board_id, e.name from tasks t, jsonb_array_elements_text(t.tags) as e(name)
    on conflict (board_id, name) do nothing`,
  // Saved board views: named filter/layout presets shared with the board.
  `create table if not exists board_views (
    id uuid primary key default gen_random_uuid(),
    board_id uuid not null references boards(id) on delete cascade,
    name text not null,
    config jsonb not null default '{}',
    created_by text not null,
    position int not null default 0,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now()
  )`,
  `create index if not exists board_views_board_idx on board_views(board_id, position)`,
  // Explicit per-plan template pick (mirrors agent_defs.plan_template_id, which
  // is the fallback). Set at creation; resolveTemplate treats it as the highest
  // link. Dead refs degrade to the agent binding via on-delete-set-null.
  `alter table conversations add column if not exists plan_template_id uuid references templates(id) on delete set null`,
  // Proactive outreach (#59): per-agent opt-in, plus one log of agent-initiated
  // contact (sweep check-ins + DMs) powering rate caps, repeat-avoidance
  // context, and admin visibility.
  `alter table agent_defs add column if not exists proactive boolean not null default false`,
  `create table if not exists outreach_events (
     id uuid primary key default gen_random_uuid(),
     agent_model text not null,
     kind text not null,
     user_id uuid references users(id) on delete cascade,
     conversation_id uuid references conversations(id) on delete set null,
     note text,
     created_at timestamptz not null default now()
   )`,
  `create index if not exists outreach_events_agent_idx on outreach_events (agent_model, kind, created_at desc)`,
  // Live inference dashboard (#48): "generating right now" scans for
  // streaming rows — tiny partial indexes keep that O(in-flight).
  `create index if not exists messages_streaming_idx on messages (created_at) where status = 'streaming'`,
  `create index if not exists channel_messages_streaming_idx on channel_messages (created_at) where status = 'streaming'`,
  // Research is multiplayer like plans: members see the run + report.
  `create table if not exists research_members (
     run_id uuid not null references research_runs(id) on delete cascade,
     user_id uuid not null references users(id) on delete cascade,
     created_at timestamptz not null default now(),
     primary key (run_id, user_id)
   )`,
  // Inbox briefing: the assistant's attention summary, regenerated only when
  // the attention fingerprint actually changes. (Superseded — see the drop at
  // the end of this array — when the per-tab briefing panel was removed in
  // favour of the daily brief. Kept verbatim here because this array is
  // append-only: a statement's index is its identity on every database that
  // already ran it.)
  `create table if not exists briefings (
     user_id uuid not null references users(id) on delete cascade,
     scope text not null default 'inbox',
     fingerprint text not null,
     conversation_id uuid references conversations(id) on delete set null,
     message_id uuid,
     summary text not null default '',
     generating boolean not null default false,
     generated_at timestamptz not null default now(),
     primary key (user_id, scope)
   )`,
  // Per-agent credentials: the secret an agent presents to prove WHO it is
  // (agent-auth), replacing the org-wide key + self-declared x-agent-name.
  // sha256 for lookup (auth never decrypts); a sealed copy so a wiped
  // fleet/.env can be re-materialized without rotating every container.
  `create table if not exists agent_keys (
     agent_id uuid primary key references agent_defs(id) on delete cascade,
     key_hash text not null unique,
     key_enc text not null,
     created_at timestamptz not null default now(),
     last_used_at timestamptz
   )`,

  // ── Merged from origin/main #202 (Mercury workspace + focus queue) ──
  // APPENDED, not merged in place. Their branch fixed the same fresh-install P0
  // by moving the forward-referencing statements to the TAIL; ours moved each
  // after its dependency and added index-keyed checksums. Adopting their order
  // would shift every index and make the checksum guard refuse to boot on any
  // database that already ran ours. Their ordering fix is therefore dropped as
  // redundant, and only their genuinely NEW statements land here — at the end,
  // which is the append-only rule this runner enforces.
  `create index if not exists messages_conversation_timeline_idx
     on messages(conversation_id, created_at desc, id desc)`,
  `alter table messages add column if not exists metadata jsonb not null default '{}'`,
  `create table if not exists inbox_focus_state (
     user_id uuid not null references users(id) on delete cascade,
     source_type text not null,
     source_id text not null,
     snoozed_until timestamptz,
     viewed_at timestamptz,
     content_fingerprint text,
     brief jsonb,
     brief_generated_at timestamptz,
     updated_at timestamptz not null default now(),
     primary key (user_id, source_type, source_id)
   )`,
  `create index if not exists inbox_focus_state_snooze_idx
     on inbox_focus_state(user_id, snoozed_until)`,
  `create table if not exists inbox_decisions (
     id uuid primary key default gen_random_uuid(),
     user_id uuid not null references users(id) on delete cascade,
     source_type text not null,
     source_id text not null,
     instruction text,
     action_id text,
     agent_model text,
     delegate_model text,
     status text not null,
     proposal jsonb,
     outcome jsonb,
     confirmation_token_hash text,
     expires_at timestamptz,
     created_at timestamptz not null default now(),
     confirmed_at timestamptz,
     completed_at timestamptz
   )`,
  `create index if not exists inbox_decisions_user_idx
     on inbox_decisions(user_id, created_at desc)`,
  `create index if not exists inbox_decisions_confirmation_idx
     on inbox_decisions(user_id, confirmation_token_hash) where status = 'proposed'`,
  `alter table inbox_decisions add column if not exists conversation_id uuid references conversations(id) on delete set null`,
  `alter table inbox_decisions add column if not exists user_message_id uuid references messages(id) on delete set null`,
  `alter table inbox_decisions add column if not exists assistant_message_id uuid references messages(id) on delete set null`,
  `alter table inbox_decisions add column if not exists focus_context jsonb`,
  `create unique index if not exists conversations_inbox_user_idx
     on conversations(user_id) where kind = 'inbox' and archived = false`,
  `create index if not exists inbox_decisions_conversation_timeline_idx
     on inbox_decisions(conversation_id, created_at desc, id desc) where conversation_id is not null`,
  // Per-user notification routing: {"<class>":"in_app"|"email"|"both"}, keyed by
  // the classes in lib/notifications.ts. `{}` means "never touched it" — the
  // defaults live in code (NOTIFY_CLASSES.fallback), not in this column, so
  // tuning them later reaches every user who hasn't formed an opinion.
  `alter table users add column if not exists notify_prefs jsonb not null default '{}'::jsonb`,
  // One row per model call that went through `runHarness` (server/harness/run.ts),
  // including the ones that never reached a model — no routable model, or a
  // refusal on a capability the harness declared it cannot work without.
  //
  // This is the PRODUCTION GROUND TRUTH behind model fitness. A bench score
  // says what a model did on ten fixtures; these rows say what it is doing on
  // your org's real work, and the two questions the model picker has to answer
  // are both aggregates over this table:
  //   contract rate  schema_valid, per harness per model, over time
  //   repair rate    repairs > 0 — a model at 40% first-pass and 95% after one
  //                  repair is USABLE; one at 40/45 is not, and nothing in
  //                  Talaria could tell those apart before this table existed.
  // `chain_step` carries which fallback actually won, so a subsystem quietly
  // limping along on 'first-routable' for a month becomes visible instead of
  // being invisible by construction. `model` is nullable because "nothing
  // routed" is a real, and important, outcome to record.
  `create table if not exists harness_runs (
     id uuid primary key default gen_random_uuid(),
     harness text not null,
     model text,
     chain_step text,
     widened boolean not null default false,
     repairs integer not null default 0,
     schema_valid boolean not null default false,
     latency_ms integer not null default 0,
     findings integer not null default 0,
     caller text not null default '',
     created_at timestamptz not null default now()
   )`,
  // Every fitness query is "this harness, this model, recently" — and the
  // matrix runs one per cell, so the ordering has to come from the index
  // rather than from a sort over the harness's whole history.
  `create index if not exists harness_runs_harness_model_idx
     on harness_runs (harness, model, created_at desc)`,
  // The sentence behind a red cell. Contract rate answers "how often does this
  // model hold the contract"; the first question anyone asks of a bad number is
  // "failed how?", and without this the row could not say — a refusal below the
  // capability floor, a reply that never closed its JSON value, and a gateway
  // 503 were all just `schema_valid = false`. The runner redacts and bounds the
  // text before it lands here (see `runError` in harness/run.ts); the model's
  // RAW reply deliberately stays out of the table, since it can be large and
  // this row is kept forever.
  `alter table harness_runs add column if not exists error text`,
  // ── WHY THE NEXT TWO STATEMENTS PREDATE THE BRANCH THAT WROTE THEM ────────
  //
  // These two were written here on `files-surface` and APPLIED to the shared
  // development database before the fitness work appended anything. Migration
  // identity is an ARRAY INDEX, so two branches that both append claim the same
  // ids, and whichever boots second refuses to start: index 232 in its array is
  // not the statement index 232 in the database ran. That is the append-only
  // rule working exactly as designed, across a boundary it cannot see.
  //
  // So the fitness branch copied them forward byte for byte and put its own
  // statements after them, which is where they still sit below. This merge
  // therefore adds nothing here — the two copies were identical and collapsed —
  // and the indices already recorded in every database stay pinned to the
  // statements that actually ran.
  // Agent filing cabinets moved from the root into one "Agents" folder
  // (see agentCategoryFolder). Existing installs already have one root folder
  // per agent, which is exactly the wall of names the move exists to clear, so
  // reparent them rather than leaving old fleets looking different from new.
  //
  // A cabinet is a ROOT folder that is either named after a live agent, or —
  // for agents since retired, whose display name is gone from agent_defs —
  // carries the category folders only agentCategoryFolder ever writes, filed by
  // the same creator, with no loose artifacts of its own (a cabinet holds
  // category folders, never files directly).
  //
  // `created_by` deliberately does NOT discriminate here: it records whoever
  // TRIGGERED the filing, so a cabinet built by a research run carries the
  // requesting human's email, not the agent's name.
  //
  // Two statements, because the root has to exist before anything can point at
  // it. Both are no-ops once no root cabinets remain.
  `insert into artifact_folders (name, created_by)
   select 'Agents', 'system'
   where not exists (select 1 from artifact_folders where parent_id is null and name = 'Agents')
     and exists (
       select 1 from artifact_folders f
       where f.parent_id is null
         and f.name <> 'Agents'
         and (
           exists (select 1 from agent_defs d where d.display_name = f.name)
           or (
             exists (
               select 1 from artifact_folders c
               where c.parent_id = f.id
                 and c.name in ('Documents', 'Media', 'Chat summaries', 'Plans', 'Research')
                 and c.created_by is not distinct from f.created_by
             )
             and not exists (select 1 from artifacts a where a.folder_id = f.id)
           )
         )
     )`,
  `update artifact_folders f
   set parent_id = (select id from artifact_folders where parent_id is null and name = 'Agents' order by created_at asc limit 1)
   where f.parent_id is null
     and f.name <> 'Agents'
     and exists (select 1 from artifact_folders where parent_id is null and name = 'Agents')
     and (
       exists (select 1 from agent_defs d where d.display_name = f.name)
       or (
         exists (
           select 1 from artifact_folders c
           where c.parent_id = f.id
             and c.name in ('Documents', 'Media', 'Chat summaries', 'Plans', 'Research')
             and c.created_by is not distinct from f.created_by
         )
         and not exists (select 1 from artifacts a where a.folder_id = f.id)
       )
     )`,
  // EVERY CASE OF EVERY FITNESS RUN, IN FULL — the audit trail the settings-row
  // archive could never be.
  //
  // WHY IT IS NOT IN `app_settings` WITH THE REST OF THE REPORT. The archived
  // record keeps transcripts only for cases that FAILED something, capped at
  // thirty, because it is one JSON row read whole on every page load. That is
  // the right shape for a drill-down and the wrong shape for verification: the
  // question "did this model actually do the work, or did our fixture just
  // accept something weak" can only be answered from a PASSING transcript, and
  // those were exactly the ones discarded. Several fixtures rewritten this
  // month were rewritten because a passing transcript turned out to show the
  // model being failed for obeying us, or passing for the wrong reason — and
  // each time the evidence had to be re-bought by re-running the sweep.
  //
  // A table can hold them: one row per case, written as it lands, pruned by
  // run rather than by size.
  `create table if not exists fitness_transcripts (
     id uuid primary key default gen_random_uuid(),
     model text not null,
     run_started_at timestamptz not null,
     harness text not null,
     case_name text not null,
     band text not null default 'standard',
     verdict text not null default 'pass',
     prompt text,
     raw text,
     turns jsonb,
     tool_calls jsonb,
     upstream jsonb,
     latency_ms integer not null default 0,
     prompt_tokens integer not null default 0,
     completion_tokens integer not null default 0,
     created_at timestamptz not null default now()
   )`,
  // Every read is "this model, this run" or "this model, latest run", and the
  // prune is "this model, older than N runs". One index serves all three.
  `create index if not exists fitness_transcripts_model_run_idx
     on fitness_transcripts (model, run_started_at desc, harness, case_name)`,
  // WHEN THE CASE STARTED, AND WHAT IT COST THE SWEEP.
  //
  // `latency_ms` is the runner's own measure of the FINAL attempt — render, the
  // model turns, the repair round-trip, the guard pass — and it is the number
  // the observed-vs-tested comparison is computed from, so it has to stay
  // exactly what production records. It therefore cannot answer either question
  // a speed comparison actually asks:
  //
  //   WHAT DID THIS CASE COST? A case whose first two requests vanished and
  //   whose third took four seconds has `latency_ms = 4000` and spent two
  //   minutes of the sweep. `wall_ms` is that two minutes.
  //
  //   WHAT WAS RUNNING ALONGSIDE IT? Under concurrency a latency figure cannot
  //   distinguish a slow model from four fast cases queued behind each other.
  //   `started_at` makes the run a timeline instead of a bag of durations.
  `alter table fitness_transcripts
     add column if not exists started_at timestamptz,
     add column if not exists wall_ms integer not null default 0`,
  // Folders became shareable. They were org-wide containers with no access of
  // their own, which made "share this folder with the team" — the commonest
  // thing a non-technical person does in a file browser — impossible to express.
  // Same three columns, same vocabulary, same kb_editors grants as docs, spaces
  // and artifacts, so folder access means exactly what it already means
  // everywhere else.
  //
  // Defaults are deliberately 'org': every folder that exists today is visible
  // to the whole workspace, and a migration must not make anyone's folders
  // vanish from anyone else's browser.
  `alter table artifact_folders add column if not exists visibility text not null default 'org'`,
  `alter table artifact_folders add column if not exists edit_policy text not null default 'org'`,
  `alter table artifact_folders add column if not exists owner_user_id uuid references users(id) on delete set null`,
  `create index if not exists artifact_folders_owner_idx on artifact_folders(owner_user_id)`,
  // Give the existing folders an owner, resolved from the `created_by` string
  // they already carry. Without this, every pre-existing human folder is
  // ownerless and only an admin could ever re-share it. Agent-created folders
  // (the Agents/ cabinets) match no user and stay ownerless on purpose — those
  // belong to the workspace, and canGovern already knows how to handle them.
  `update artifact_folders f
   set owner_user_id = (
     select u.id from users u
     where u.email = f.created_by or u.name = f.created_by
     order by u.id limit 1
   )
   where f.owner_user_id is null
     and f.created_by is not null
     and exists (select 1 from users u where u.email = f.created_by or u.name = f.created_by)`,
  // WORKSPACE SECRETS — the credentials an agent may USE without ever reading.
  //
  // A DOC, NOT A ROW, because that is how they actually arrive. A deploy needs a
  // PAT, a registry password and a signing key together; making somebody create
  // three unrelated secrets and remember which three go together is how the
  // wrong one gets used. One doc holds one or more entries, and a single secret
  // is simply a doc with one — so there is one shape to grant, audit and revoke
  // rather than two.
  //
  // `kind` separates the two lifetimes. A 'vault' doc is durable and belongs to
  // the workspace. A 'relay' is a ONE-SHOT: somebody pastes a credential into
  // chat so an agent can do one thing with it, and it is consumed on first
  // resolve and never persisted anywhere a model can reach.
  `create table if not exists workspace_secrets (
     id uuid primary key default gen_random_uuid(),
     name text unique not null,
     title text not null,
     kind text not null default 'vault',
     note text,
     created_by text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now(),
     expires_at timestamptz,
     uses_remaining integer,
     last_used_at timestamptz
   )`,
  // The entries. `value_cipher` is sealed with the same envelope
  // `llm_endpoints.api_key_cipher` uses (secretbox.ts), so a database dump is not
  // a credential dump and one key rotation covers both. Nothing else in the row
  // is sensitive: the KEY is what a model sees.
  `create table if not exists workspace_secret_entries (
     secret_id uuid not null references workspace_secrets(id) on delete cascade,
     key text not null,
     label text not null,
     value_cipher text not null,
     primary key (secret_id, key)
   )`,
  // WHO MAY RESOLVE IT. No grant means nobody — a secret somebody creates and
  // forgets is inert, which is the safe direction for this table to fail in.
  `create table if not exists workspace_secret_grants (
     secret_id uuid not null references workspace_secrets(id) on delete cascade,
     agent_model text not null,
     granted_by text,
     granted_at timestamptz not null default now(),
     primary key (secret_id, agent_model)
   )`,
  // WHERE A CREDENTIAL MAY BE SPENT. Substitution was blind to destination: a
  // handle resolved wherever it appeared, so an agent talked into pushing to
  // somebody else's mirror handed over a live token and every layer downstream
  // saw an ordinary tool call. The model was the only boundary.
  //
  // NULL/EMPTY MEANS UNRESTRICTED, which is what every secret created before
  // this has — the check is opt-in, so nothing that worked yesterday stops. A
  // non-empty list is an operator saying "this credential is for these hosts",
  // and `resolveHandles` then refuses anything else AND anything whose
  // destination it cannot read at all.
  `alter table workspace_secrets add column if not exists allowed_hosts text[]`,
  // ── WORKING SECRETS: the ones a PERSON needs back ─────────────────────────
  //
  // Everything above this line is a credential an agent SPENDS and nobody ever
  // reads — no reveal verb, not for an admin, not once. That property is load-
  // bearing and these columns do not weaken it: `revealable` defaults FALSE, so
  // every credential that already exists, and every one the admin panel creates,
  // keeps exactly the guarantee it had.
  //
  // What is new is a different noun sharing the same store. Somebody building a
  // feature has a staging key their two teammates also need, and today the
  // options are Slack, a sticky note, or a .env passed around — all of which are
  // worse than a place that seals it, shares it deliberately and writes down
  // every look. `revealable = true` marks those, and ONLY those, as readable by
  // the people named in `workspace_secret_readers`.
  //
  // IT IS NOT AN ARTIFACT ROW, deliberately, though it wears one's clothes in
  // the Files browser. An artifact body is indexed for retrieval, exported to
  // Google, downloadable, and reachable unauthenticated at /api/artifacts/
  // public/$slug. A credential in that pipeline is a credential on the open
  // internet one visibility click later. So the value stays here, sealed, with
  // no content path — and only the PLACEMENT is artifact-shaped.
  `alter table workspace_secrets add column if not exists revealable boolean not null default false`,
  `alter table workspace_secrets add column if not exists owner_user_id uuid references users(id) on delete set null`,
  `alter table workspace_secrets add column if not exists folder_id uuid references artifact_folders(id) on delete set null`,
  // WHO MAY LOOK. Distinct from `workspace_secret_grants`, which is who may
  // SPEND — two verbs, two audiences, and conflating them is how an agent ends
  // up holding a value it only ever needed to use. A human here can reveal; an
  // agent there can spend and can never read.
  `create table if not exists workspace_secret_readers (
     secret_id uuid not null references workspace_secrets(id) on delete cascade,
     user_id uuid not null references users(id) on delete cascade,
     granted_by text,
     granted_at timestamptz not null default now(),
     primary key (secret_id, user_id)
   )`,
  `create index if not exists workspace_secrets_folder_idx on workspace_secrets(folder_id)`,
  // ── SECRET FOLDERS: organisation that belongs to the Secrets view ─────────
  //
  // THE FIRST ATTEMPT FILED SECRETS INTO ARTIFACT FOLDERS, on the theory that
  // one filing system beats two. It is the wrong theory here. A folder in Files
  // is a place for DOCUMENTS — it shows up in the file browser, it carries
  // artifact sharing, and a secret filed into it was invisible from the folder
  // it claimed to be in. What people actually want is to tidy their credentials
  // where their credentials live, and to hand a teammate the whole "Checkout
  // rewrite" set in one gesture rather than six.
  //
  // So these are their own folders, in their own namespace, and `folder_id`
  // above goes away unused.
  `alter table workspace_secrets drop column if exists folder_id`,
  `create table if not exists secret_folders (
     id uuid primary key default gen_random_uuid(),
     name text not null,
     owner_user_id uuid references users(id) on delete cascade,
     created_at timestamptz not null default now()
   )`,
  `alter table workspace_secrets add column if not exists secret_folder_id uuid references secret_folders(id) on delete set null`,
  `create index if not exists workspace_secrets_secret_folder_idx on workspace_secrets(secret_folder_id)`,
  // SHARING A FOLDER SHARES WHAT IS IN IT, now and later. That "and later" is
  // the point: a set somebody is actively working on gains a credential next
  // week, and re-sharing it to the same four people is the step everybody
  // forgets. Access is therefore resolved at READ time as the union of a
  // secret's own grants and its folder's — never copied down onto rows, which
  // would freeze the membership at the moment of sharing.
  `create table if not exists secret_folder_readers (
     folder_id uuid not null references secret_folders(id) on delete cascade,
     user_id uuid not null references users(id) on delete cascade,
     granted_by text,
     granted_at timestamptz not null default now(),
     primary key (folder_id, user_id)
   )`,
  `create table if not exists secret_folder_grants (
     folder_id uuid not null references secret_folders(id) on delete cascade,
     agent_model text not null,
     granted_by text,
     granted_at timestamptz not null default now(),
     primary key (folder_id, agent_model)
   )`,
  // ── RESEARCH BECOMES A CONVERSATION ───────────────────────────────────────
  //
  // A research run was a one-shot: ask a question, get a cited report, and the
  // only thing anyone could do with it afterwards was read it. No way to say
  // "dig into the second point", "this source is stale", or to have that
  // discussion with the two colleagues the run was shared with. A view whose
  // whole content is a document does not need to be a view.
  //
  // So a run gets a conversation, exactly the way a plan has one — the surface
  // that already solves this: everyone talks to the same agent beside the same
  // living document. `kind = 'research'` joins 'chat' and 'plan'.
  //
  // MEMBERSHIP IS NOT DUPLICATED. `research_members` already says who a run is
  // shared with, and conversation access derives from it rather than from a
  // second list in `conversation_members`. Two spellings of "who can see this"
  // is how a person keeps access to the talk after losing it to the report.
  `alter table research_runs add column if not exists conversation_id uuid references conversations(id) on delete set null`,
  `create index if not exists research_runs_conversation_idx on research_runs(conversation_id)`,
  // A FOLLOW-UP EXTENDS THE REPORT IT CAME FROM, rather than minting a second
  // document about the same subject. "Dig into the second point" produced an
  // unrelated run with its own report and its own source numbering, so the
  // answer to one question lived in two places that did not reference each
  // other — and the reader had to assemble it.
  //
  // The child row still exists, because provenance is worth keeping: who asked
  // what, when, and how much it cost. What it does NOT get is its own artifact.
  `alter table research_runs add column if not exists parent_run_id uuid references research_runs(id) on delete set null`,
  `create index if not exists research_runs_parent_idx on research_runs(parent_run_id)`,
  // ── AGENT ROLE TEMPLATES ──────────────────────────────────────────────────
  // The starting point for a new agent, expressed as a BUSINESS ROLE rather
  // than a person. Talaria ships and maintains a common set in code
  // (api/src/agent_role_templates.rs); this table is the org's own additions,
  // which is the half that cannot live in the repo. `slug` is unique so an org
  // template can deliberately shadow a built-in of the same name — the org's
  // version of "Support Agent" should win over ours.
  `create table if not exists agent_role_templates (
     id uuid primary key default gen_random_uuid(),
     slug text not null unique,
     name text not null,
     role text not null,
     department text not null,
     description text not null default '',
     soul text not null,
     created_by text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // ── APPENDED, because migration identity is an ARRAY INDEX ───────────────
  // Everything above has already run in real databases at the indices it
  // holds. New statements take the next free ones; splicing renumbers every
  // statement after the splice and every existing install refuses to boot on
  // the checksum mismatch, which is the guard working rather than a bug.
  // ── Durable runs (server/runs/) ────────────────────────────────────────────
  // ONE row per long action, and the noun the codebase has been missing. A run
  // is a SEQUENCE OF STEPS OVER A CHECKPOINT: resuming means re-entering the
  // definition's `step()` with the last PERSISTED checkpoint, which is what
  // makes it survive a tab close, a view change, a restart and a deploy.
  //
  // What each of those cost before this table existed (engines now in Rust —
  // the costs are why the table is shaped like this): a restart mid-research
  // marked the user's run FAILED; the fitness surface was a status blob in
  // app_settings driven by a bare `void fn()`, so a deploy left state
  // 'running' forever with nothing driving it; retrieval migrations had the
  // same fire-and-forget shape; work dispatch tracked liveness in a
  // process-local Set with an explicit TODO(multi-instance).
  //
  // `state` is not a check constraint on purpose: the six values are declared
  // in the runs driver (api/src/runs/define.rs, `RunState`), and a constraint
  // here would make every new state a migration on a hot table for no
  // protection the driver does not already give (every write is a
  // compare-and-set on state + lease_owner).
  //
  // `awaiting` is the state worth naming: a run PARKED on a human decision.
  // `decision` carries the question and, later, the answer, because a question
  // that lives only in the process that raised it is gone the moment you open
  // the approval on another device. `approval_key` is the dedupe handle the
  // Rust approvals engine's announce and nag machinery keys on
  // (api/src/approvals.rs).
  //
  // `lease_owner` / `lease_expires_at` mirror the Redis lease that actually
  // enforces mutual exclusion. Both, deliberately: Redis is what another
  // instance TESTS before taking a run, and these columns are what the reclaim
  // query SCANS — Redis has no index over "every run whose lease expired", and
  // keeping one would mean a second copy of every in-flight run id.
  `create table if not exists runs (
     id uuid primary key default gen_random_uuid(),
     kind text not null,
     owner_user_id uuid references users(id) on delete cascade,
     subject_type text,
     subject_id text,
     state text not null default 'queued',
     phase text not null default '',
     checkpoint jsonb,
     input jsonb not null default '{}'::jsonb,
     result jsonb,
     error text,
     attempt integer not null default 0,
     lease_owner text,
     lease_expires_at timestamptz,
     approval_key text,
     decision jsonb,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now(),
     started_at timestamptz,
     finished_at timestamptz
   )`,
  // THE RECLAIM QUERY: "every run nobody is driving any more". Partial, because
  // the interesting rows are the live ones and a finished run is dead weight in
  // an index that a sweep hits every few seconds forever — this stays the size
  // of the in-flight set, not of the history.
  `create index if not exists runs_reclaim_idx
     on runs (lease_expires_at asc nulls first, created_at asc)
     where state in ('queued', 'running')`,
  // THE OTHER REAL QUERY: "this user's active runs", newest activity first, for
  // the strip and the list. `awaiting` is in the partial predicate because a
  // run parked on a question the user has to answer is the most active thing
  // they have, and leaving it out would hide exactly the row that needs them.
  `create index if not exists runs_owner_active_idx
     on runs (owner_user_id, state, updated_at desc)
     where state in ('queued', 'running', 'awaiting')`,
  // Approvals joins back the other way — one pending decision to the run it
  // parked. Unique so a second row cannot claim the same key: the key is
  // derived from (kind, run id, question key), so a duplicate would mean two
  // runs announcing as one approval and one of them never being decided.
  `create unique index if not exists runs_approval_key_idx
     on runs (approval_key) where approval_key is not null`,

  // ── THE DAILY BRIEF: one document per person per day, WRITTEN ONCE AND ONLY
  //    EVER APPENDED TO ─────────────────────────────────────────────────────
  //
  // The brief opens two hours before the workday (the Rust brief engine,
  // api/src/daily_brief/) and
  // then follows the day: a ticket moves, an approval lands, a DM arrives, and
  // the brief LEARNS about it. What it must never do is rewrite itself. A
  // person who read their brief at 08:00 and comes back at 14:00 has to be
  // able to find the thing they read — and to see what changed under it —
  // which a regenerated document cannot offer at any level of prompt care,
  // because the earlier text no longer exists.
  //
  // So immutability is SCHEMA, not discipline. `daily_brief_entries` rows are
  // insert-only: nothing in the brief engine (api/src/daily_brief/) issues an
  // UPDATE against
  // them, and the one mutable column in the whole feature is the parent row's
  // `read_seq` (how far the reader got), which is about the reader and not
  // about the content. An item that resolves does not get edited or deleted;
  // a NEW row is appended with `supersedes` pointing at the row it retires,
  // and the view is a fold over the log in `seq` order.
  //
  // That is also what makes the surface honest under failure. A sweep that
  // half-completes leaves a shorter log, never a corrupted document, and the
  // next sweep appends what it missed — because the diff is computed against
  // the FOLD, not against a snapshot the sweep is trusted to have written.
  `create table if not exists daily_briefs (
     id uuid primary key default gen_random_uuid(),
     user_id uuid not null references users(id) on delete cascade,
     -- The LOCAL calendar date, resolved in 'zone' at open time. A date rather
     -- than a timestamp because "which brief" is a question about the reader's
     -- day, and the unique constraint below is what makes a double-firing
     -- scheduler tick a no-op instead of a second brief.
     brief_date date not null,
     zone text not null default 'UTC',
     -- The assistant that wrote it, captured at open time. Recorded rather
     -- than joined because the owner may re-point or rename their assistant
     -- later, and a brief is a document with an author, not a live view.
     agent_model text,
     agent_name text,
     -- The mirrored artifact (share, export, public link). DERIVED from the
     -- log and rewritten on every append, so it can be deleted or fail to
     -- write without the brief losing anything.
     artifact_id uuid references artifacts(id) on delete set null,
     -- The append cursor. Held here so a concurrent sweep cannot mint two
     -- entries at the same seq (the unique index below is the enforcement).
     last_seq integer not null default 0,
     -- How far the reader has read, and the ONLY column here that a normal day
     -- updates. New-since-you-looked is a property of the reader.
     read_seq integer not null default 0,
     last_swept_at timestamptz,
     created_at timestamptz not null default now(),
     unique (user_id, brief_date)
   )`,
  `create index if not exists daily_briefs_user_idx on daily_briefs(user_id, brief_date desc)`,
  `create table if not exists daily_brief_entries (
     id uuid primary key default gen_random_uuid(),
     brief_id uuid not null references daily_briefs(id) on delete cascade,
     seq integer not null,
     -- 'lede'     the assistant's opening read on the day (seq 1)
     -- 'item'     something that needs the owner, as it first appeared
     -- 'change'   the same source, materially different — supersedes the last
     -- 'resolved' the source stopped needing them — supersedes the last
     -- 'note'     the assistant narrating a batch of changes
     kind text not null,
     section text not null default 'action',
     -- inbox-focus's keyOf(sourceType, sourceId). The identity the fold
     -- groups on and the diff compares against; null for narrative entries.
     source_key text,
     source_type text,
     source_id text,
     source_href text,
     -- inbox-focus's sourceFingerprint. The whole change detector: same key
     -- + same fingerprint means nothing happened and nothing is appended.
     fingerprint text,
     supersedes uuid references daily_brief_entries(id) on delete set null,
     priority text,
     status_label text,
     badge jsonb,
     title text not null default '',
     body text not null default '',
     evidence jsonb not null default '[]'::jsonb,
     created_at timestamptz not null default now()
   )`,
  // The fold's only query, and the guard that makes `last_seq` a real cursor
  // rather than a hint: two sweeps racing to append cannot both win a seq.
  `create unique index if not exists daily_brief_entries_seq_idx on daily_brief_entries(brief_id, seq)`,
  `create index if not exists daily_brief_entries_key_idx on daily_brief_entries(brief_id, source_key)`,
  // WHICH APPEND WROTE THIS ROW. The timeline groups entries into "at 11:04,
  // three things moved", and the first version of that grouping derived the
  // batch by truncating `created_at` to the second — which is correct exactly
  // as long as two appends never land in the same second. They can: a realtime
  // nudge and a scheduler tick reach `sweepBrief` together, and the whole point
  // of the timeline is that it is an honest record of when things were learned.
  // A batch is a fact about the write, so it is stored rather than inferred.
  `alter table daily_brief_entries add column if not exists batch uuid`,
  `create index if not exists daily_brief_entries_batch_idx on daily_brief_entries(brief_id, batch)`,

  // ── DELEGATED REPLIES: the assistant answering a chat for its owner ───────
  //
  // READING A MESSAGE IS NOT ANSWERING IT, which is the whole reason this
  // exists. The brief's first version resolved a conversation line when the
  // unread count reached zero — so glancing at Priya's question told the
  // document it had been handled, and the one thing the surface is for ("who is
  // still waiting on me") was the thing it got wrong. A conversation is open
  // until somebody REPLIES, and that is derived from the message log rather
  // than from a read cursor.
  //
  // Once a line can stay open on "read, not answered", the obvious next thing
  // is for the assistant to be allowed to close it. That is a delegation from
  // the OWNER to their own assistant — not an admin-granted `Perm`, which
  // describes what a person may do — so it lives here, scoped to one person's
  // conversations and revocable per thread.
  //
  // A GRANT WITH NO `channel_id` IS THE STANDING ONE (every DM); a row with one
  // covers that thread alone. `revoked_at` rather than a delete: who was allowed
  // to speak for someone, and when that stopped, is exactly the history you want
  // when a reply turns out to have been wrong.
  `create table if not exists assistant_reply_grants (
     id uuid primary key default gen_random_uuid(),
     user_id uuid not null references users(id) on delete cascade,
     channel_id uuid references channels(id) on delete cascade,
     granted_at timestamptz not null default now(),
     revoked_at timestamptz
   )`,
  // Two partial indexes, not one constraint, because a NULL `channel_id` is the
  // standing grant and Postgres treats NULLs as distinct in a unique index —
  // so the standing grant needs its own predicate or a person could accumulate
  // five of them and revoking one would look like it did nothing.
  `create unique index if not exists assistant_reply_grants_thread_idx
     on assistant_reply_grants(user_id, channel_id) where channel_id is not null and revoked_at is null`,
  `create unique index if not exists assistant_reply_grants_standing_idx
     on assistant_reply_grants(user_id) where channel_id is null and revoked_at is null`,

  // A reply the assistant WROTE but has not been allowed to send.
  //
  // `in_reply_to_seq` is what makes a draft honest over time: it names the
  // message the reply answers, so a draft written against "can I start outreach?"
  // is visibly stale once the person has sent two more messages. Approving a
  // stale draft would post an answer to a question that has moved on, and
  // without this column there is no way to know that happened.
  `create table if not exists assistant_reply_drafts (
     id uuid primary key default gen_random_uuid(),
     user_id uuid not null references users(id) on delete cascade,
     channel_id uuid not null references channels(id) on delete cascade,
     in_reply_to_seq integer not null,
     agent_model text,
     content text not null,
     -- pending | sent | rejected. A draft overtaken by a new message is not a
     -- fourth status: staleness is DERIVED by comparing 'in_reply_to_seq' to the
     -- channel, so it cannot drift out of date the way a stored flag would.
     status text not null default 'pending',
     -- Set when the assistant sent it under a standing grant rather than an
     -- approval, so "who let this happen" is answerable from the row itself.
     delegated boolean not null default false,
     message_id uuid references channel_messages(id) on delete set null,
     created_at timestamptz not null default now(),
     decided_at timestamptz,
     decided_by uuid references users(id) on delete set null
   )`,
  `create index if not exists assistant_reply_drafts_open_idx
     on assistant_reply_drafts(user_id, channel_id) where status = 'pending'`,

  // ── TALKING TO YOUR ASSISTANT ABOUT A LINE, AND KEEPING IT ────────────────
  //
  // This started ephemeral on purpose — no row, nothing indexed, on the theory
  // that a person asks loose half-formed questions about their own day and
  // would stop if those were minuted. That theory was wrong about the thing
  // people actually do: they ask, get an answer, click into the ticket, come
  // back — and an ephemeral thread is gone by the time they return, so the
  // conversation cannot survive the ONE navigation it exists to prompt.
  //
  // So it persists, scoped to the brief and the line it is about. `source_key`
  // null is the conversation about the whole day; a key ties it to one line, so
  // a question about the ledger ticket is still there when you come back from
  // the ledger ticket.
  //
  // PER BRIEF, NOT PER LINE FOREVER. `brief_id` is in the key, so tomorrow's
  // brief starts its conversations clean even where the same ticket appears
  // again. A brief is a document about one day and its margin notes belong to
  // that day; carrying them forward would mean today's page opening with an
  // argument from Tuesday.
  //
  // CONSEQUENCE, STATED HERE BECAUSE IT IS EASY TO MISS: the reply harness
  // (`briefer:daily-chat`) declared no `redact` on the explicit grounds that
  // nothing was saved. That is no longer true, and it now redacts — a
  // credential quoted out of a ticket title would otherwise sit in this table
  // for the life of the brief. (Later: the table AND the harness are gone —
  // see the drop at the end of this array — but the reasoning is kept because
  // it is the argument for any saved chat redacting.)
  `create table if not exists brief_chat_messages (
     id uuid primary key default gen_random_uuid(),
     brief_id uuid not null references daily_briefs(id) on delete cascade,
     user_id uuid not null references users(id) on delete cascade,
     -- Null = the conversation about the day as a whole.
     source_key text,
     seq integer not null,
     role text not null,
     content text not null default '',
     created_at timestamptz not null default now()
   )`,
  `create unique index if not exists brief_chat_seq_idx
     on brief_chat_messages(brief_id, coalesce(source_key, ''), seq)`,
  `create index if not exists brief_chat_thread_idx
     on brief_chat_messages(brief_id, source_key, seq)`,
  // Preferred reasoning effort — the user's platform default, applied wherever
  // a model they use publishes the level (a level string like 'high', or null
  // for "always the model's own default"). Inert by construction on models
  // without a published ladder: surfaces only offer what the metadata vouches
  // for, so a stale level never reaches a request.
  //
  // APPENDED, NOT FILED NEXT TO preferred_model: a statement's index is its
  // identity in schema_migrations, so anything but the end of the array trips
  // the checksum check on every database that already ran past this point —
  // which is exactly the boot-refusal this line caused the first time it was
  // written.
  `alter table users add column if not exists preferred_effort text`,

  // The per-tab briefing panel is gone — the daily brief is the one summary a
  // person is given — so the briefings cache it wrote has no writer and no
  // reader. Dropped, APPEND-ONLY as ever: the create above stays where it has
  // always been and this runs after it on every database.
  `drop table if exists briefings`,

  // Same for the brief's own chat thread. Asking about a line happens from the
  // sidebar assistant panel now, which carries its own (already-persisted)
  // conversation — a second per-line thread beside it was a second chat to
  // find, and the panel is the one people already have open.
  `drop table if exists brief_chat_messages`,

  // The assistant panel's conversation is SEGMENTED now — many instances per
  // owner, picked from a dropdown — so the one-live-inbox-conversation-per-user
  // guarantee this index enforced is gone. Instances are created explicitly
  // and archived, never deduplicated. (The create above stays, append-only as
  // ever; existing installs keep their single row as their first instance.)
  `drop index if exists conversations_inbox_user_idx`,

  // ── PLAN DRAFTS: a ticket-draft JOB's durable half ────────────────────────
  //
  // The run row (same uuid, kind 'plan-draft') owns the STATE MACHINE —
  // queued/running/done/error, the lease, the reclaim sweep. This table owns
  // the DOMAIN: which conversation, which board the tickets were drafted for,
  // and the proposals themselves as jsonb — which is why a draft survives a
  // closed browser, a reloaded tab and a restarted server: the client asks
  // "is there a draft for this conversation?" and the answer is a row, not a
  // memory. `proposals` is written once by the run (the agent's output) and
  // then by PATCHes from the review walk, so edits survive a reload too.
  //
  // APPENDED, NOT FILED NEXT TO the runs tables it belongs beside — the first
  // version of this change did file it there, and every database that had
  // already migrated past the runs block refused to boot on the checksum
  // mismatch, which is the guard doing its job. Index identity beats topical
  // order; the comment is the map.
  `create table if not exists plan_drafts (
     id uuid primary key default gen_random_uuid(),
     conversation_id uuid not null references conversations(id) on delete cascade,
     created_by uuid references users(id) on delete set null,
     source text not null,
     agent_model text not null,
     routed_model text,
     tier text,
     board_id uuid,
     template_id uuid,
     proposals jsonb not null default '[]'::jsonb,
     note text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // THE one real query: "the latest draft for this conversation" — the
  // review's way back after a reload. Partial over the live states would not
  // help it (it wants finished drafts most of all), so a plain covering index
  // on the conversation's timeline.
  `create index if not exists plan_drafts_conversation_idx
     on plan_drafts (conversation_id, created_at desc)`,

  // ── ADMIN-DECLARED EFFORT LADDERS ──────────────────────────────────────────
  //
  // The effort feature's contract is "offered only where the model metadata
  // vouches for it", and the only vouching voice was the provider's catalog.
  // That left every minimal OpenAI-compatible self-host (vLLM, Ollama, a
  // hand-rolled gateway — GET /models answering `{id}` and nothing else) with
  // no picker forever, no matter what the weights behind it accept. This
  // column is the second voice: an ADMIN declaring "this endpoint's build of
  // <model> takes these levels" — the same standing a declared capability
  // fact has over a catalog one (a human outranks a provider's silence), with
  // the same honesty rule: the declaration REPLACES the catalog's ladder for
  // that endpoint's model, it never merges with it. Keyed by upstream model
  // id, exactly like model_prices beside it.
  `alter table llm_endpoints add column if not exists model_efforts jsonb not null default '{}'::jsonb`,

  // ── PER-USER TIME ZONE ─────────────────────────────────────────────────────
  //
  // The zone a person's brief opens in and their digest arrives in. Nullable
  // on purpose: null IS the setting "follow the workspace zone" (brief_config
  // / digest_config → TZ env → UTC), so the fallback chain lives in the
  // column's null state rather than a sentinel value that would need its own
  // validation. The value is an IANA name, validated at the profile-PUT
  // boundary and trusted after that; a stale or hand-edited bad name degrades
  // to UTC inside localMoment rather than stopping scheduled work.
  `alter table users add column if not exists timezone text`,

  // ── ORG SHARED DRIVE ────────────────────────────────────────────────────────
  //
  // The Shared Drive provisioning creates (google_org_connection.shared_drive_
  // id) — the team-owned container everyone at the Workspace domain can reach.
  // Kept SEPARATE from drive_folder_id (the export target, which provisioning
  // also points at the drive's root) so an admin can retarget exports into a
  // subfolder without losing track of the drive itself.
  `alter table google_org_connection add column if not exists shared_drive_id text`,

  // ── PER-AGENT EMAIL ALIAS ───────────────────────────────────────────────────
  //
  // An OPTIONAL override of an agent's derived send address. The default is
  // derived, not stored: the org account's plus-address for the agent's slug
  // (org+triage@domain — the Rust aliasing derivation, api/src/google/org.rs),
  // which needs no storage and
  // no Google-side setup. This column exists only for the rare agent whose
  // address should differ — a verified send-as, a differently-named plus-tag —
  // which is why it is null for every row this migration touches.
  `alter table agent_defs add column if not exists email_alias text`,

  // ── BRIEF MIRRORS INTO THE AGENT CABINETS ──────────────────────────────────
  //
  // Brief mirrors used to file at the root of My Files, where they piled up
  // one "Daily brief — <date>" doc per day per person. They now file under
  // Agents/<agent>/Briefs like every other agent output (see
  // agentCategoryFolder), and the mirror self-heals the folder on any later
  // append — but a finished day never appends again, so installs that already
  // have briefs need the move done for them.
  //
  // Two statements, because the Agents root has to exist before anything can
  // point at it. Both are no-ops on installs with no mirrored briefs (fresh
  // ones included), and a brief someone already filed by hand keeps its
  // folder — only rootless mirrors move.
  //
  // THE SECOND STATEMENT WAS REVISED IN PLACE after one dev database had
  // already applied it — the boot-time checksum check refused the edit, which
  // is exactly what it is for. The revision ships as its own statement at the
  // END of this array instead (see "brief mirrors, take two"); this one stays
  // byte-for-byte what that database recorded. Do not "fix" it to match.
  `insert into artifact_folders (name, created_by)
   select 'Agents', 'system'
   where not exists (select 1 from artifact_folders where parent_id is null and name = 'Agents')
     and exists (select 1 from daily_briefs where artifact_id is not null)`,
  `with names as (
     select distinct coalesce(b.agent_name, 'Your assistant') as name
     from daily_briefs b
     where b.artifact_id is not null
   ),
   root as (
     select id from artifact_folders where parent_id is null and name = 'Agents' limit 1
   ),
   inserted as (
     insert into artifact_folders (name, parent_id, created_by)
     select n.name, r.id, 'system'
     from names n cross join root r
     where not exists (
       select 1 from artifact_folders f where f.parent_id = r.id and f.name = n.name
     )
     returning id, name
   ),
   agent_folders as (
     select id, name from inserted
     union
     select f.id, f.name
     from artifact_folders f
     cross join root r
     join names n on f.name = n.name
     where f.parent_id = r.id
   ),
   briefs as (
     insert into artifact_folders (name, parent_id, created_by)
     select 'Briefs', a.id, 'system'
     from agent_folders a
     where not exists (
       select 1 from artifact_folders g where g.parent_id = a.id and g.name = 'Briefs'
     )
     returning id, parent_id
   )
   update artifacts art
   set folder_id = (
     select g.id
     from briefs g
     join agent_folders a on g.parent_id = a.id
     join names n on a.name = n.name
     join daily_briefs b on b.artifact_id = art.id and coalesce(b.agent_name, 'Your assistant') = n.name
     limit 1
   )
   where art.folder_id is null
     and exists (select 1 from daily_briefs b where b.artifact_id = art.id)`,

  // ── ORG-WIDE BOARDS ────────────────────────────────────────────────────────
  //
  // The workspace's own surfaces (the Helpdesk — see the Rust boards engine,
  // api/src/boards.rs). The flag marks ownership; access is materialized as
  // ordinary board_members rows by the ensure and sign-in grants there, so
  // nothing about how boards are listed, shared, or authorized changes.
  `alter table boards add column if not exists org_wide boolean not null default false`,

  // ── BRIEF MIRRORS, TAKE TWO ────────────────────────────────────────────────
  //
  // The reparent above only points a mirror at a Briefs folder it CREATED —
  // its `briefs` CTE is the bare insert. An agent whose Briefs folder the
  // runtime append path had already built (the brief engine creates it on
  // append, so this is any upgrade where a brief landed between the two boots)
  // was missed: the folder existed, the insert created nothing,
  // and that agent's rootless mirrors stayed at My Files forever — the exact
  // install the migration was written for.
  //
  // This is the revision of that statement, with the union arm that also
  // collects the pre-existing Briefs folders. It exists as its own entry, and
  // not as an edit to the one above, because that one had already applied to
  // a dev database when the gap was found — the append-only checksum check
  // refused the in-place edit, correctly, so the fix appends. A no-op
  // everywhere the earlier statement already covered every agent (the folders
  // did not exist when it ran, so its insert covered them all).
  `with names as (
     select distinct coalesce(b.agent_name, 'Your assistant') as name
     from daily_briefs b
     where b.artifact_id is not null
   ),
   root as (
     select id from artifact_folders where parent_id is null and name = 'Agents' limit 1
   ),
   inserted as (
     insert into artifact_folders (name, parent_id, created_by)
     select n.name, r.id, 'system'
     from names n cross join root r
     where not exists (
       select 1 from artifact_folders f where f.parent_id = r.id and f.name = n.name
     )
     returning id, name
   ),
   agent_folders as (
     select id, name from inserted
     union
     select f.id, f.name
     from artifact_folders f
     cross join root r
     join names n on f.name = n.name
     where f.parent_id = r.id
   ),
   briefs_new as (
     insert into artifact_folders (name, parent_id, created_by)
     select 'Briefs', a.id, 'system'
     from agent_folders a
     where not exists (
       select 1 from artifact_folders g where g.parent_id = a.id and g.name = 'Briefs'
     )
     returning id, parent_id
   ),
   briefs as (
     select id, parent_id from briefs_new
     union
     -- An agent whose Briefs folder the code path already built is not in the
     -- insert above, but its mirrors still need to point at that folder.
     select g.id, g.parent_id
     from artifact_folders g
     join agent_folders a on g.parent_id = a.id
     where g.name = 'Briefs'
   )
   update artifacts art
   set folder_id = (
     select g.id
     from briefs g
     join agent_folders a on g.parent_id = a.id
     join names n on a.name = n.name
     join daily_briefs b on b.artifact_id = art.id and coalesce(b.agent_name, 'Your assistant') = n.name
     limit 1
   )
   where art.folder_id is null
     and exists (select 1 from daily_briefs b where b.artifact_id = art.id)`,

  // ── DB-BACKED PASSWORD ACCOUNTS ────────────────────────────────────────────
  // Replaces env AUTH_USERS. One row per account: the scrypt hash produced by
  // hashPassword() in auth/password.ts (format scrypt$N$r$p$salt$hash, params
  // in-band), keyed by the unique lowercased email and linked to the users row
  // it authenticates. user_id is the primary key, so one account per person;
  // deleting the person deletes the account, removing the account keeps the
  // person. Precedents: llm_api_keys, agent_keys, mcp_user_credentials.
  `create table if not exists user_password_credentials (
     user_id uuid primary key references users(id) on delete cascade,
     email text not null unique,
     password_hash text not null,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now(),
     last_used_at timestamptz
   )`,
  // ── Full token accounting (usage.ts) ──────────────────────────────────────
  // prompt/completion were never the whole bill. Anthropic prices cache WRITES
  // at 1.25x input and cache READS at 0.1x input, both SEPARATE from
  // input_tokens (so the ledger understated); OpenAI-compatible providers fold
  // cached input into prompt_tokens at the full rate (so it overstated).
  // Reasoning tokens ride inside completion_tokens at the output rate —
  // recorded for visibility, never re-priced. Splitting them out is what makes
  // the ledger match the invoice.
  `alter table usage_events add column if not exists cache_write_tokens integer not null default 0`,
  `alter table usage_events add column if not exists cache_read_tokens integer not null default 0`,
  `alter table usage_events add column if not exists reasoning_tokens integer not null default 0`,

  // ── Per-key gateway policy (#265) ──────────────────────────────────────────
  // A spend cap and a request-rate ceiling attached to the key itself, set by
  // the key's owner in Settings → API keys. The cap rides the #243 budget
  // machinery (see checkBudget in llm-gateway.ts, which min-merges it with any
  // admin ceiling — a key owner can lower their own limit, never raise past an
  // admin's) over the org budget window; the rate ceiling is a fixed-window
  // Redis counter at the llm.v1 route. All three null by default: unlimited.
  `alter table llm_api_keys add column if not exists spend_cap_tokens bigint`,
  `alter table llm_api_keys add column if not exists spend_cap_usd numeric`,
  `alter table llm_api_keys add column if not exists rate_limit_per_minute integer`,

  // ── The plan-draft key is a conversation OR a channel ─────────────────────
  // plan_drafts.conversation_id was born referencing conversations(id), but
  // the same commit that created it also wired the CHANNEL Plan button to
  // store the channel id there (channels are not conversations) — so every
  // channel draft insert died on this constraint: the POST answered 500 with
  // an orphaned queued run behind it, which the sweep then drove (a billed
  // model call whose saveResult updated zero rows). Found while porting the
  // plan-draft plane to Rust. Dropped rather than re-pointed: nothing hard-
  // deletes conversations (the cascade never fired), and channel deletion
  // was never covered by this constraint in the first place.
  `alter table plan_drafts drop constraint if exists plan_drafts_conversation_id_fkey`,

  // ── MERGE THE FORKED USERS (Google sign-in on a claimed email) ───────────
  // A sign-in used to resolve people by sub alone, and subs are per-door
  // (google:<subject> vs password:<email>) — so a Google login for an email
  // that already had a row forked a second users row and the person kept two
  // identities: their admin powers on one, their Google sessions on the
  // other. Sign-in links by email now (users.rs link_by_email); this
  // statement merges the rows the old behavior already forked, at boot,
  // before the api starts. One survivor per lower(email) group — admin
  // first, then lowest id — takes over everything pointing at its
  // duplicates, and the duplicate rows are deleted. Everything runs inside
  // ONE statement on purpose: each element of this array is its own
  // transaction, and a merge split across elements could die half-done with
  // no way to re-run the first half. A second boot finds no groups and
  // no-ops.
  //
  // Deliberately untouched: audit_log.actor, tasks.assigned_to/created_by,
  // channel_messages.author and the other email/name-keyed text columns
  // (history, keyed by what humans read); channels.dm_key (rewriting a
  // merged DM's key could collide with the survivor's own DM channel on
  // channels_dm_key_idx — channel_members is re-pointed, so the history
  // stays visible). The survivor KEEPS its sub: password login reads it off
  // the row, and the next Google sign-in moves it via link_by_email — this
  // statement never guesses which door the person will use next. Membership
  // rows the survivor already holds win; the duplicate's colliding row dies
  // in the final cascade. Live sessions of merged-away rows age out
  // (Redis, 7-day TTL); those people sign in once more and land on the
  // survivor.
  `with
     grp as (
       select id,
              lower(email)                                          as email_key,
              row_number() over (partition by lower(email)
                                 order by (role = 'admin') desc, id) as rn,
              count(*)     over (partition by lower(email))          as n
       from users
       where email is not null and email <> ''
     ),
     pairs as (
       select g.id as dup_id, s.id as survivor_id
       from grp g
       join grp s on s.email_key = g.email_key and s.rn = 1
       where g.rn > 1 and s.n > 1
     ),

     conversations_rp as (
       update conversations c set user_id = p.survivor_id
       from pairs p where c.user_id = p.dup_id
     ),
     boards_rp as (
       update boards b set owner_id = p.survivor_id
       from pairs p where b.owner_id = p.dup_id
     ),
     notifications_rp as (
       update notifications n set user_id = p.survivor_id
       from pairs p where n.user_id = p.dup_id
     ),
     llm_api_keys_rp as (
       update llm_api_keys k set user_id = p.survivor_id
       from pairs p where k.user_id = p.dup_id
     ),
     rag_collections_rp as (
       update rag_collections r set owner_user_id = p.survivor_id
       from pairs p where r.owner_user_id = p.dup_id
     ),
     outreach_rp as (
       update outreach_events e set user_id = p.survivor_id
       from pairs p where e.user_id = p.dup_id
     ),
     inbox_decisions_rp as (
       update inbox_decisions d set user_id = p.survivor_id
       from pairs p where d.user_id = p.dup_id
     ),
     runs_rp as (
       update runs r set owner_user_id = p.survivor_id
       from pairs p where r.owner_user_id = p.dup_id
     ),
     secret_folders_rp as (
       update secret_folders f set owner_user_id = p.survivor_id
       from pairs p where f.owner_user_id = p.dup_id
     ),
     agent_defs_rp as (
       update agent_defs d set owner_user_id = p.survivor_id
       from pairs p where d.owner_user_id = p.dup_id
     ),

     teams_rp as (
       update teams t set created_by = p.survivor_id
       from pairs p where t.created_by = p.dup_id
     ),
     invites_rp as (
       update invites i set accepted_user_id = p.survivor_id
       from pairs p where i.accepted_user_id = p.dup_id
     ),
     channels_rp as (
       update channels c set created_by = p.survivor_id
       from pairs p where c.created_by = p.dup_id
     ),
     uploads_rp as (
       update uploads u set uploaded_by = p.survivor_id
       from pairs p where u.uploaded_by = p.dup_id
     ),
     kb_comments_rp as (
       update kb_comments c set author_user_id = p.survivor_id
       from pairs p where c.author_user_id = p.dup_id
     ),
     kb_docs_rp as (
       update kb_docs d set owner_user_id = p.survivor_id
       from pairs p where d.owner_user_id = p.dup_id
     ),
     kb_spaces_rp as (
       update kb_spaces s set owner_user_id = p.survivor_id
       from pairs p where s.owner_user_id = p.dup_id
     ),
     artifacts_rp as (
       update artifacts a set owner_user_id = p.survivor_id
       from pairs p where a.owner_user_id = p.dup_id
     ),
     artifact_folders_rp as (
       update artifact_folders f set owner_user_id = p.survivor_id
       from pairs p where f.owner_user_id = p.dup_id
     ),
     google_org_conn_rp as (
       update google_org_connection g set connected_by = p.survivor_id
       from pairs p where g.connected_by = p.dup_id
     ),
     google_pending_owner_rp as (
       update google_pending_actions a set owner_user_id = p.survivor_id
       from pairs p where a.owner_user_id = p.dup_id
     ),
     google_pending_decided_rp as (
       update google_pending_actions a set decided_by = p.survivor_id
       from pairs p where a.decided_by = p.dup_id
     ),
     messages_rp as (
       update messages m set author_user_id = p.survivor_id
       from pairs p where m.author_user_id = p.dup_id
     ),
     research_runs_rp as (
       update research_runs r set owner_user_id = p.survivor_id
       from pairs p where r.owner_user_id = p.dup_id
     ),
     workspace_secrets_rp as (
       update workspace_secrets s set owner_user_id = p.survivor_id
       from pairs p where s.owner_user_id = p.dup_id
     ),
     drafts_rp as (
       update assistant_reply_drafts d set user_id = p.survivor_id
       from pairs p where d.user_id = p.dup_id
     ),
     drafts_decided_rp as (
       update assistant_reply_drafts d set decided_by = p.survivor_id
       from pairs p where d.decided_by = p.dup_id
     ),
     plan_drafts_rp as (
       update plan_drafts d set created_by = p.survivor_id
       from pairs p where d.created_by = p.dup_id
     ),

     user_agent_access_rp as (
       update user_agent_access a set user_id = p.survivor_id
       from pairs p
       where a.user_id = p.dup_id
         and not exists (select 1 from user_agent_access x
                         where x.user_id = p.survivor_id
                           and x.agent_model = a.agent_model)
     ),
     team_members_rp as (
       update team_members m set user_id = p.survivor_id
       from pairs p
       where m.user_id = p.dup_id
         and not exists (select 1 from team_members x
                         where x.user_id = p.survivor_id
                           and x.team_id = m.team_id)
     ),
     board_members_rp as (
       update board_members m set user_id = p.survivor_id
       from pairs p
       where m.user_id = p.dup_id
         and not exists (select 1 from board_members x
                         where x.user_id = p.survivor_id
                           and x.board_id = m.board_id)
     ),
     mcp_user_access_rp as (
       update mcp_user_access a set user_id = p.survivor_id
       from pairs p
       where a.user_id = p.dup_id
         and not exists (select 1 from mcp_user_access x
                         where x.user_id = p.survivor_id
                           and x.server_id = a.server_id)
     ),
     mcp_user_credentials_rp as (
       update mcp_user_credentials c set user_id = p.survivor_id
       from pairs p
       where c.user_id = p.dup_id
         and not exists (select 1 from mcp_user_credentials x
                         where x.user_id = p.survivor_id
                           and x.server_id = c.server_id)
     ),
     user_permissions_rp as (
       update user_permissions u set user_id = p.survivor_id
       from pairs p
       where u.user_id = p.dup_id
         and not exists (select 1 from user_permissions x
                         where x.user_id = p.survivor_id
                           and x.perm = u.perm)
     ),
     channel_members_rp as (
       update channel_members m set user_id = p.survivor_id
       from pairs p
       where m.user_id = p.dup_id
         and not exists (select 1 from channel_members x
                         where x.user_id = p.survivor_id
                           and x.channel_id = m.channel_id)
     ),
     conversation_members_rp as (
       update conversation_members m set user_id = p.survivor_id
       from pairs p
       where m.user_id = p.dup_id
         and not exists (select 1 from conversation_members x
                         where x.user_id = p.survivor_id
                           and x.conversation_id = m.conversation_id)
     ),
     research_members_rp as (
       update research_members m set user_id = p.survivor_id
       from pairs p
       where m.user_id = p.dup_id
         and not exists (select 1 from research_members x
                         where x.user_id = p.survivor_id
                           and x.run_id = m.run_id)
     ),
     inbox_focus_state_rp as (
       update inbox_focus_state f set user_id = p.survivor_id
       from pairs p
       where f.user_id = p.dup_id
         and not exists (select 1 from inbox_focus_state x
                         where x.user_id = p.survivor_id
                           and x.source_type = f.source_type
                           and x.source_id = f.source_id)
     ),
     secret_readers_rp as (
       update workspace_secret_readers r set user_id = p.survivor_id
       from pairs p
       where r.user_id = p.dup_id
         and not exists (select 1 from workspace_secret_readers x
                         where x.user_id = p.survivor_id
                           and x.secret_id = r.secret_id)
     ),
     folder_readers_rp as (
       update secret_folder_readers r set user_id = p.survivor_id
       from pairs p
       where r.user_id = p.dup_id
         and not exists (select 1 from secret_folder_readers x
                         where x.user_id = p.survivor_id
                           and x.folder_id = r.folder_id)
     ),
     daily_briefs_rp as (
       update daily_briefs b set user_id = p.survivor_id
       from pairs p
       where b.user_id = p.dup_id
         and not exists (select 1 from daily_briefs x
                         where x.user_id = p.survivor_id
                           and x.brief_date = b.brief_date)
     ),
     grants_thread_rp as (
       update assistant_reply_grants g set user_id = p.survivor_id
       from pairs p
       where g.user_id = p.dup_id
         and g.channel_id is not null
         and g.revoked_at is null
         and not exists (select 1 from assistant_reply_grants x
                         where x.user_id = p.survivor_id
                           and x.channel_id = g.channel_id
                           and x.revoked_at is null)
     ),
     grants_standing_rp as (
       update assistant_reply_grants g set user_id = p.survivor_id
       from pairs p
       where g.user_id = p.dup_id
         and g.channel_id is null
         and g.revoked_at is null
         and not exists (select 1 from assistant_reply_grants x
                         where x.user_id = p.survivor_id
                           and x.channel_id is null
                           and x.revoked_at is null)
     ),
     grants_revoked_rp as (
       update assistant_reply_grants g set user_id = p.survivor_id
       from pairs p
       where g.user_id = p.dup_id
         and g.revoked_at is not null
     ),

     google_conn_dupe as (
       delete from google_connections c using pairs p
       where c.user_id = p.dup_id
         and exists (select 1 from google_connections x
                     where x.user_id = p.survivor_id)
     ),
     google_conn_rp as (
       update google_connections c set user_id = p.survivor_id
       from pairs p
       where c.user_id = p.dup_id
         and not exists (select 1 from google_connections x
                         where x.user_id = p.survivor_id)
     ),
     password_creds_dupe as (
       delete from user_password_credentials c using pairs p
       where c.user_id = p.dup_id
         and exists (select 1 from user_password_credentials x
                     where x.user_id = p.survivor_id)
     ),
     password_creds_rp as (
       update user_password_credentials c set user_id = p.survivor_id
       from pairs p
       where c.user_id = p.dup_id
         and not exists (select 1 from user_password_credentials x
                         where x.user_id = p.survivor_id)
     ),

     kb_editors_rp as (
       update kb_editors e set principal_id = p.survivor_id::text
       from pairs p
       where e.principal_type = 'user'
         and e.principal_id = p.dup_id::text
         and not exists (select 1 from kb_editors x
                         where x.item_type = e.item_type
                           and x.item_id = e.item_id
                           and x.principal_type = 'user'
                           and x.principal_id = p.survivor_id::text)
     ),
     rag_access_rp as (
       update rag_collection_access a set principal_id = p.survivor_id::text
       from pairs p
       where a.principal_type = 'user'
         and a.principal_id = p.dup_id::text
         and not exists (select 1 from rag_collection_access x
                         where x.collection_id = a.collection_id
                           and x.principal_type = 'user'
                           and x.principal_id = p.survivor_id::text)
     ),

     gone as (
       delete from users u using pairs p where u.id = p.dup_id returning u.id
     )
   select count(*) as merged_rows from gone`,

  // The research-run permalink became a path (/research/<id>) on 2026-09-02;
  // notification hrefs written before that day carry /research?r=<id>, which
  // opens the bare research view with nothing selected. Two one-shot repairs:
  // the notification rows the inbox timeline and bell link through, and the
  // persisted daily-brief rows that render the same href. Idempotent — after
  // the first run no row matches the guard.
  `update notifications
     set href = replace(href, '/research?r=', '/research/')
   where href like '/research?r=%'`,

  `update daily_brief_entries
     set source_href = replace(source_href, '/research?r=', '/research/')
   where source_href like '/research?r=%'`,
  // Personal assistants' board access — the request half of the one-step
  // grant. A request names a board and an agent model; the board's editors
  // approve (which writes the board_agents row) or decline. ONE open request
  // per (board, agent): the partial unique index is the dedup, not handler
  // logic. A declined request can be re-filed — the index covers 'open'
  // only — because the approver is always free to decline again.
  `create table if not exists board_agent_requests (
     id uuid primary key default gen_random_uuid(),
     board_id uuid not null references boards(id) on delete cascade,
     agent_model text not null,
     requested_by_user_id uuid references users(id) on delete set null,
     reason text,
     status text not null default 'open',
     decided_by uuid references users(id) on delete set null,
     created_at timestamptz not null default now(),
     decided_at timestamptz
   )`,
  `create unique index if not exists board_agent_requests_one_open
     on board_agent_requests (board_id, agent_model) where status = 'open'`,

  // The unread scan every badge rides: the bell's count, /api/unreads, the
  // brief's notification arm — all of them filter on exactly these rows. The
  // partial index keeps the scan an index scan at any inbox size; the rows
  // already read (the vast majority, forever) never enter the picture.
  `create index if not exists notifications_unread_idx
     on notifications (user_id) where read_at is null`,

  // Read cursors for agent threads and plans — the piece they always lacked:
  // channels have channel_members.last_read_seq, conversations had nothing,
  // so an agent reply that landed unseen stayed "new" forever. One table for
  // both kinds, keyed (conversation, person); the owner is a row here like
  // anyone else (unlike plan membership, where the owner lives on the
  // conversation). Monotonic by contract — writers advance with greatest(),
  // never write raw. The column default never fires (the upsert always binds);
  // a missing row counts as cursor -1 — conversations number from seq 0,
  // unlike channels' 1-based counter, so "never opened" must outrank seq 0.
  `create table if not exists conversation_reads (
     conversation_id uuid not null references conversations(id) on delete cascade,
     user_id uuid not null references users(id) on delete cascade,
     last_read_seq integer not null default 0,
     updated_at timestamptz not null default now(),
     primary key (conversation_id, user_id)
   )`,

  // One device browser per row — the closed-tab half of notifications. The
  // endpoint is the push service's unique handle for a subscription, so
  // unique(endpoint) makes subscribe idempotent across devices AND people
  // (a browser hands the same endpoint to whoever asks); p256dh/auth are the
  // per-subscription keys RFC 8291 encrypts the payload against. last_seen_at
  // is the liveness signal: a 2xx delivery touches it, and a dead endpoint
  // answers 404/410 and is deleted outright.
  `create table if not exists push_subscriptions (
     id uuid primary key default gen_random_uuid(),
     user_id uuid not null references users(id) on delete cascade,
     endpoint text unique not null,
     p256dh text not null,
     auth text not null,
     created_at timestamptz not null default now(),
     last_seen_at timestamptz not null default now()
   )`,
  `create index if not exists push_subscriptions_user_idx
     on push_subscriptions (user_id)`,

  // Ticket threads — a task's discussion becomes a conversations row of new
  // kind 'ticket', linked the way research_runs links its discussion
  // (conversation_id, nullable: the thread is opened on demand, never at
  // task-create). on delete set null, the research precedent — an orphaned
  // kind='ticket' conversation matches no access predicate and no rail: dead
  // but harmless, rather than taking the history with the task.
  `alter table tasks
     add column if not exists conversation_id uuid
     references conversations(id) on delete set null`,
  `create index if not exists tasks_conversation_idx on tasks (conversation_id)`,

  // The backfill: one thread per COMMENTED task, so every legacy comment is
  // already home when the comment table goes away. Owner ladder — creator,
  // first human commenter, first board member — because conversations need a
  // human owner while created_by/comment authors are email-or-NAME-or-model
  // (the route's email.or(name) fallback wrote names for every user without
  // an email), so a human resolves by email then name — case-insensitively,
  // because legacy rows carry whatever casing that day's session had — and
  // an agent string resolves to neither; binder ladder — first agent
  // assignee, else the org
  // default agent — the same ladders ensure_task_conversation walks at
  // runtime, written as SQL so this runs exactly once at boot instead of per
  // task. A task where BOTH ladders miss is skipped: its comments die with
  // the drop, called out here so nobody hunts for them later (a board with
  // no members and no org agent has nobody to own or answer a thread anyway).
  `with pairs as (
    select t.id as task_id, gen_random_uuid() as conv_id,
      coalesce(
        (select u.id from users u where lower(u.email) = lower(t.created_by)),
        (select u.id from users u where lower(u.name) = lower(t.created_by)),
        (select coalesce((select x.id from users x where lower(x.email) = lower(c.author)),
                          (select x.id from users x where lower(x.name) = lower(c.author)))
          from task_comments c
          where c.task_id = t.id
            and (exists (select 1 from users x where lower(x.email) = lower(c.author))
              or exists (select 1 from users x where lower(x.name) = lower(c.author)))
          order by c.created_at asc limit 1),
        (select bm.user_id from board_members bm
          where bm.board_id = t.board_id order by bm.created_at asc limit 1)
      ) as owner_id,
      coalesce(
        (select a.model from jsonb_array_elements_text(t.assignees)
            with ordinality a(model, ord)
          where a.model not like 'user:%' order by a.ord limit 1),
        (select d.model from agent_defs d
          where d.enabled and d.owner_user_id is null
          order by d.created_at asc limit 1)
      ) as agent_model
    from tasks t
    where t.conversation_id is null
      and exists (select 1 from task_comments c where c.task_id = t.id)
  ),
  ins as (
    insert into conversations (id, user_id, agent_model, title, kind)
    select p.conv_id, p.owner_id, p.agent_model, left(t.title, 80), 'ticket'
    from pairs p join tasks t on t.id = p.task_id
    where p.owner_id is not null and p.agent_model is not null
    on conflict do nothing
    returning id
  ),
  lnk as (
    update tasks t set conversation_id = i.id
    from ins i join pairs p on p.conv_id = i.id
    where t.id = p.task_id and t.conversation_id is null
  )
  select count(*) as threads from ins`,

  // Comments become messages, ids preserved — the retrieval brain's
  // source_id values stay valid across the cutover, no reindex needed.
  // Human authors (email or name resolves to a users row) land as user turns
  // with author_user_id; agent strings land as assistant turns carrying
  // metadata.agent, exactly what the runtime writers emit. seq is arrival
  // order per thread from 0, honouring the (conversation_id, seq) unique key;
  // on conflict do nothing makes a replayed dump a no-op rather than a
  // double-write.
  `with src as (
    select c.id, c.task_id, c.author, c.content, c.created_at,
      coalesce((select x.id from users x where lower(x.email) = lower(c.author)),
               (select x.id from users x where lower(x.name) = lower(c.author))) as author_user_id
    from task_comments c join tasks t on t.id = c.task_id
    where t.conversation_id is not null
  ),
  ord as (
    select id, task_id,
      row_number() over (partition by task_id order by created_at, id) - 1 as seq
    from src
  )
  insert into messages (id, conversation_id, seq, role, content, status,
      created_at, author_user_id, metadata)
  select s.id, t.conversation_id, o.seq,
    case when s.author_user_id is null then 'assistant' else 'user' end,
    s.content, 'complete', s.created_at, s.author_user_id,
    case when s.author_user_id is null
      then jsonb_build_object('agent', s.author) else '{}'::jsonb end
  from src s join ord o on o.id = s.id join tasks t on t.id = s.task_id
  on conflict (conversation_id, seq) do nothing`,

  // Threads carry their inherited recency: updated_at is what sorts a
  // conversation anywhere it appears, and a thread answering with its
  // backfill-moment creation time would sort as brand new forever. The
  // honest stamp is the thread's last message time — EARLIER than the row's
  // creation, set backward on purpose; coalesce keeps a message-less thread
  // (none from this backfill, but the statement is general) at its creation.
  `update conversations c set updated_at = coalesce(
    (select max(m.created_at) from messages m where m.conversation_id = c.id),
    c.updated_at)
  where c.kind = 'ticket'`,

  // The table's last reader is gone — comments ARE thread messages now, and
  // every runtime path (the comments door, the chat door, the reindex and
  // unindex walks) reads `messages` joined through tasks.conversation_id.
  // Kept through the whole cutover so a pre-drop api binary running beside
  // the new one (a rolling deploy) never 500s on a missing table; dropped
  // only now that no reader exists.
  //
  // The backfill's one loss is here and nowhere else: a commented task whose
  // owner ladder AND binder both failed (no resolvable human, no agent
  // anywhere) never got its thread, and its comments die with this table —
  // a handful of rows across the fleet, none on boards anyone works.
  `-- deliberate: comments ARE thread messages now; the table's last reader
  -- is gone, and a commented task whose backfill ladders both failed loses
  -- its comments here (called out above) — the cutover is worth that edge.
drop table if exists task_comments`,

  // When a streaming assistant row last moved. Age (created_at) was the only
  // liveness signal the sweep and the working flags had, and a long agent
  // turn — the kind that builds a knowledgebase for an hour — reads as dead
  // at ten minutes while it is still streaming. The persist loop stamps this
  // on every flush; liveness becomes "is it still writing", not "is it old".
  // Existing rows stamp at migration time, which only ever ages a stale
  // streaming row into the sweep one boot sooner — the honest direction.
  `alter table messages add column if not exists streamed_at timestamptz not null default now()`,

  // A ticket's discussion is a channel now — the comms engine owns the room
  // (edit, reactions, threads, mention-driven replies), and this column is
  // the whole linkage. The room is never in anyone's rail because task rooms
  // carry no channel_members rows: access is board membership, decided in
  // channel_role, not rows anyone provisions. Task deleted → the room dies
  // with it (messages ride the FK cascade, the activity purge keys on the
  // channel id). The unique partial index is the ensure's race brake: two
  // clients opening the same ticket's discussion both land on the one room.
  `alter table channels add column if not exists task_id uuid references tasks(id) on delete cascade`,
  `create unique index if not exists channels_task_idx on channels (task_id) where task_id is not null`,

  // THE COPY: every ticket conversation becomes its task's room. Message ids
  // are carried verbatim — the same trick the comment cutover used — so
  // brain points indexed before this boot keep naming rows that still exist,
  // and the next backfill sweep converges on them instead of duplicating.
  // Only COMPLETE turns copy: streaming corpses and error stubs die with the
  // conversation below (nothing ever indexed them). A ticket that somehow
  // already spoke in its new room keeps THAT history — the room is the
  // surface that shipped, its words win, and the old thread rides the
  // delete. The owner ladder is the api's (task_thread_owner), walked in
  // SQL: creator by email/name, first human assignee, any board member; a
  // ticket nobody can hold a room for loses its thread with the link — the
  // api's ensure refuses the same ticket with a 409.
  `do $$
  declare
    rec record;
    v_room uuid;
    v_owner uuid;
    v_topic text;
  begin
    for rec in
      select t.id, t.board_id, t.conversation_id, t.created_by, t.title, t.assignees
      from tasks t
      where t.conversation_id is not null
    loop
      select u.id into v_owner from users u
        where lower(u.email) = lower(rec.created_by) or lower(u.name) = lower(rec.created_by)
        limit 1;
      if v_owner is null then
        select u.id into v_owner
          from jsonb_array_elements_text(rec.assignees) with ordinality as a(v, ord)
          join users u on u.id::text = replace(a.v, 'user:', '')
          where a.v like 'user:%'
          order by a.ord
          limit 1;
      end if;
      if v_owner is null then
        select bm.user_id into v_owner from board_members bm
          where bm.board_id = rec.board_id
          order by bm.created_at asc limit 1;
      end if;
      if v_owner is null then
        continue;
      end if;
      select c.title into v_topic from conversations c where c.id = rec.conversation_id;
      insert into channels (name, topic, created_by, task_id)
        values (left(rec.title, 60), v_topic, v_owner, rec.id)
        on conflict (task_id) where task_id is not null do nothing;
      select id into v_room from channels where task_id = rec.id;
      if v_room is not null and not exists
          (select 1 from channel_messages where channel_id = v_room) then
        insert into channel_messages
          (id, channel_id, seq, author_type, author, content, status,
           created_at, attachments, guard)
        select m.id, v_room, m.seq,
               case when m.role = 'user' then 'user' else 'agent' end,
               case when m.role = 'user'
                    then coalesce(u.email, u.name, m.metadata->>'agent', 'user')
                    else coalesce(m.metadata->>'agent', 'agent') end,
               m.content, 'complete', m.created_at, m.attachments, m.guard
        from messages m
        left join users u on u.id = m.author_user_id
        where m.conversation_id = rec.conversation_id
          and m.role in ('user','assistant') and m.status = 'complete'
        on conflict do nothing;
        update channels c set msg_seq = coalesce(
          (select max(seq) from channel_messages where channel_id = v_room), 0)
        where c.id = v_room;
      end if;
    end loop;
  end $$`,

  // The threads are rooms now. kind='ticket' conversations — linked or
  // orphaned — go, their complete messages already copied (or, for the
  // ownerless and orphaned edges, counted in the copy's comment above);
  // messages ride the FK cascade.
  `delete from conversations where kind = 'ticket'`,

  `-- deliberate: the conversation link is the room's task_id now — every
  -- reader of this column was re-pointed before this drop, and the history
  -- it named lives on in channel_messages with its ids carried verbatim.
alter table tasks drop column if exists conversation_id`,

  // Repo hygiene rules, per grant: the branch work is based on (null = the
  // repo's own default), whether the agent may push the base at all
  // ('branches_only' is the default posture — work lives on a branch and a
  // human merges; 'free' is the explicit opt-in), and an optional required
  // prefix for the agent's branches. Enforced by the rendered pre-push hook,
  // not only GitHub's branch protection — private repos on a free plan have
  // no protection, and the platform's own gate should not depend on the
  // org's plan.
  `alter table workbench_repos add column if not exists base_branch text`,
  `alter table workbench_repos add column if not exists push_mode text not null default 'branches_only'`,
  `alter table workbench_repos add column if not exists branch_prefix text`,
  // ── PROJECT ENV STORES ────────────────────────────────────────────────────
  //
  // The dev-env half of the secret system: per-REPO KEY=VALUE stores an
  // agent's build genuinely needs (a project's .env), sealed with the same
  // envelope workspace_secret_entries uses. The VISIBILITY CLASS is the
  // opposite of the vault and the table says so: these values ARE
  // materialized into the agent's container by the fleet render, so an
  // agent can read them — exactly what a developer's own .env is for. Never
  // put an org credential here; that is what workspace_secrets (never
  // revealed, substituted only at spend boundaries) exists for. Access
  // control is the EXISTING repo grant: an agent granted the repo gets its
  // env, nothing else does.
  `create table if not exists repo_env (
     repo text not null,
     key text not null,
     value_cipher text not null,
     created_by text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now(),
     primary key (repo, key)
   )`,
  // The Anthropic-protocol surface cache: the harness auth plane's one-time
  // lookup. When an endpoint's base URL answers /v1/messages (the probe in
  // workbench/harnesses.rs), the verdict lands here — every later render
  // arms Claude Code with zero network. The static reference table
  // (gateway/provider.rs anthropic_base) answers the known providers before
  // any probe runs.
  `alter table llm_endpoints add column if not exists anthropic_base text`,

  // First-class teams: an org principal (people + agents) that expands at
  // auth time onto multiplayer surfaces, platform views/perms, and MCP tools.
  // Boards keep boards.team_id as ownership; these tables are the rest.
  `alter table teams add column if not exists description text`,
  `alter table teams add column if not exists denied_views text[] not null default '{}'`,
  `alter table teams add column if not exists allowed_manage_views text[] not null default '{}'`,
  `create table if not exists team_agents (
     team_id uuid not null references teams(id) on delete cascade,
     agent_model text not null,
     created_at timestamptz not null default now(),
     primary key (team_id, agent_model)
   )`,
  `create table if not exists team_permissions (
     team_id uuid not null references teams(id) on delete cascade,
     perm text not null,
     allowed boolean not null,
     primary key (team_id, perm)
   )`,
  `create table if not exists mcp_team_access (
     server_id uuid not null references mcp_servers(id) on delete cascade,
     team_id uuid not null references teams(id) on delete cascade,
     allowed boolean not null default true,
     tools text[],
     primary key (server_id, team_id)
   )`,
  `create table if not exists channel_teams (
     channel_id uuid not null references channels(id) on delete cascade,
     team_id uuid not null references teams(id) on delete cascade,
     created_at timestamptz not null default now(),
     primary key (channel_id, team_id)
   )`,
  `create table if not exists conversation_teams (
     conversation_id uuid not null references conversations(id) on delete cascade,
     team_id uuid not null references teams(id) on delete cascade,
     created_at timestamptz not null default now(),
     primary key (conversation_id, team_id)
   )`,
  `create table if not exists research_teams (
     run_id uuid not null references research_runs(id) on delete cascade,
     team_id uuid not null references teams(id) on delete cascade,
     created_at timestamptz not null default now(),
     primary key (run_id, team_id)
   )`,
  // Workbench builtins are opencode, Pi, and Oh My Pi. Claude Code and Codex
  // are retired: strip them from every profile, reset the shipped `dev`
  // profile to the canonical list, and clear per-agent picks that named a
  // retired harness (null = Auto = the profile's first = opencode).
  `update workbench_profiles
     set harnesses = coalesce((
       select jsonb_agg(value)
       from jsonb_array_elements(harnesses) as t(value)
       where value #>> '{}' not in ('claude-code', 'codex')
     ), '[]'::jsonb)
     where harnesses @> '["claude-code"]'::jsonb
        or harnesses @> '["codex"]'::jsonb`,
  `update workbench_profiles
     set harnesses = '["opencode", "pi", "oh-my-pi"]'::jsonb,
         description = 'A sandboxed development environment: coding harnesses (opencode, Pi, Oh My Pi) working repo checkouts under the platform-owned git flow.'
     where slug = 'dev'`,
  `update agent_defs
     set workbench_harness = null
     where workbench_harness in ('claude-code', 'codex')`,
  `alter table mcp_servers add column if not exists package jsonb`,
  `alter table mcp_servers add column if not exists env_enc text`,

  // ── Run observability (2026-09-18): per-agent container resource samples
  // written by the Rust api's agent-resource-sample scheduler job; run
  // transcripts live in artifacts (kind 'run-transcript'), pruned by the
  // same job per app_settings.observability.transcriptRetentionDays.
  `create table if not exists agent_resource_samples (
     id bigint generated always as identity primary key,
     agent_model text not null,
     container text not null,
     cpu_percent double precision not null default 0,
     mem_bytes bigint not null default 0,
     pids bigint not null default 0,
     taken_at timestamptz not null default now()
   )`,
  `create index if not exists agent_resource_samples_agent_time
     on agent_resource_samples (agent_model, taken_at)`,

  // Workchains (TALA-30): tasks linked into ordered pipelines (A -> B -> C)
  // with human/agent handoffs. Steps reference tasks with on delete cascade,
  // so a deleted ticket drops out of its chain on its own; deleting the
  // workchain unlinks the tickets (the cascade fires the other way) and
  // never touches them. (Appended at the END — the first cut of #394 sat
  // mid-array, and every deployed instance's append-only checksum guard
  // refused to boot on it: migrations only ever go at the bottom.)
  `create table if not exists task_workchains (
     id uuid primary key default gen_random_uuid(),
     board_id uuid not null references boards(id) on delete cascade,
     name text not null,
     created_by text,
     paused boolean not null default false,
     position integer not null default 0,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  `create table if not exists task_workchain_steps (
     id uuid primary key default gen_random_uuid(),
     workchain_id uuid not null references task_workchains(id) on delete cascade,
     task_id uuid not null references tasks(id) on delete cascade,
     position integer not null default 0,
     created_at timestamptz not null default now(),
     unique(workchain_id, task_id)
   )`,
  // v1 invariant: a task lives in at most one workchain, board-wide. The
  // routes enforce it with a friendly 409 first; the index is what makes it
  // true under a race.
  `create unique index if not exists task_workchain_steps_one_chain on task_workchain_steps(task_id)`,
  `create table if not exists work_wait (
     task_id uuid primary key references tasks(id) on delete cascade,
     agent_model text not null,
     reason text not null,
     queued_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  `create index if not exists work_wait_agent_time on work_wait (agent_model, queued_at)`,
  // ── TALA-35: workchains become a DAG. Edges replace the ordered list as
  //  the model: a wire is (fromStep, toStep); the linear v1 order derives
  //  into consecutive edges so existing chains keep working unchanged. The
  //  steps' positions stay (the migration reads them; the api keeps the
  //  PATCH positions verb as a linear rebuild over edges), and canvas_x/y
  //  hold the node canvas's free placement (null = auto-layout).
  `create table if not exists task_workchain_edges (
     id uuid primary key default gen_random_uuid(),
     workchain_id uuid not null references task_workchains(id) on delete cascade,
     from_step uuid not null references task_workchain_steps(id) on delete cascade,
     to_step uuid not null references task_workchain_steps(id) on delete cascade,
     created_at timestamptz not null default now(),
     unique(workchain_id, from_step, to_step)
   )`,
  `create index if not exists task_workchain_edges_from
     on task_workchain_edges (workchain_id, from_step)`,
  `create index if not exists task_workchain_edges_to
     on task_workchain_edges (workchain_id, to_step)`,
  // v1 linear orders derive into edges: consecutive steps in the chain's
  // read order (position, then created_at — the same tiebreak the reader
  // uses) become one wire each. Two ranked copies joined on rn = rn + 1, so
  // a chain with duplicated positions still derives a connected line.
  `insert into task_workchain_edges (workchain_id, from_step, to_step)
   select a.workchain_id, a.id, b.id
   from (
     select id, workchain_id,
            row_number() over (partition by workchain_id order by position, created_at) as rn
     from task_workchain_steps
   ) a
   join (
     select id, workchain_id,
            row_number() over (partition by workchain_id order by position, created_at) as rn
     from task_workchain_steps
   ) b on b.workchain_id = a.workchain_id and b.rn = a.rn + 1`,
  `alter table task_workchain_steps
     add column if not exists canvas_x integer`,
  `alter table task_workchain_steps
     add column if not exists canvas_y integer`,
  // Chat chips: links an agent produced, tools it exposed, and the approval
  // a protected action is waiting on. unlocked_tools is the grant an approval
  // leaves on the conversation — the unlock chip is the visible half.
  `alter table messages add column if not exists chips jsonb not null default '[]'`,
  `alter table channel_messages add column if not exists chips jsonb not null default '[]'`,
  `alter table conversations add column if not exists unlocked_tools jsonb not null default '[]'`,
  `create table if not exists chat_approvals (
     id uuid primary key default gen_random_uuid(),
     kind text not null,
     summary text not null default '',
     payload jsonb not null default '{}',
     external_id text,
     agent_model text,
     owner_user_id uuid references users(id) on delete set null,
     conversation_id uuid references conversations(id) on delete cascade,
     channel_id uuid references channels(id) on delete cascade,
     message_id uuid,
     status text not null default 'pending',
     decided_by uuid references users(id) on delete set null,
     created_at timestamptz not null default now(),
     decided_at timestamptz
   )`,
  `create unique index if not exists chat_approvals_external_idx on chat_approvals(external_id) where external_id is not null and status = 'pending'`,
  `create index if not exists chat_approvals_pending_idx on chat_approvals(status, created_at desc)`,
  // Provider-reported spend. Additive only: a rolling deploy still has the
  // previous release reading model_prices / price_in/out / auto_prices, so
  // those columns stay. This release does not treat them as a source of truth.
  `alter table usage_events add column if not exists provider_cost numeric`,
  `alter table usage_events add column if not exists cost_source text`,
  `alter table usage_events add column if not exists cost_provider text`,
  `alter table usage_events add column if not exists cost_variant text`,
  `alter table usage_events add column if not exists cost_fetched_at timestamptz`,
  `alter table usage_events add column if not exists generation_id text`,
  `create index if not exists usage_events_unpriced_generation_idx on usage_events(generation_id) where generation_id is not null and provider_cost is null`,
  `create table if not exists provider_spend (
     id uuid primary key default gen_random_uuid(),
     endpoint_id uuid not null references llm_endpoints(id) on delete cascade,
     provider text not null,
     variant text not null default '',
     model text not null default '',
     window_start timestamptz not null,
     window_end timestamptz not null,
     cost_usd numeric not null,
     prompt_tokens bigint,
     completion_tokens bigint,
     requests integer,
     source text not null,
     fetched_at timestamptz not null default now(),
     unique (endpoint_id, source, window_start, model, variant)
   )`,
  `create index if not exists provider_spend_window_idx on provider_spend(window_start, endpoint_id)`,
  `create table if not exists provider_prices (
     id uuid primary key default gen_random_uuid(),
     endpoint_id uuid not null references llm_endpoints(id) on delete cascade,
     provider text not null,
     model text not null,
     variant text not null default '',
     price_in_per_mtok numeric,
     price_out_per_mtok numeric,
     source text not null,
     fetched_at timestamptz not null default now(),
     unique (endpoint_id, model, variant)
   )`,
  `alter table llm_endpoints add column if not exists archived_prices jsonb`,
  // One-shot copy of the editable rate card. Does not clear the live columns.
  `update llm_endpoints set archived_prices = jsonb_build_object(
     'priceInPerMtok', price_in_per_mtok,
     'priceOutPerMtok', price_out_per_mtok,
     'modelPrices', model_prices,
     'autoPrices', auto_prices,
     'archivedAt', to_char(now() at time zone 'utc', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"')
   ) where archived_prices is null
     and (price_in_per_mtok is not null or price_out_per_mtok is not null
          or model_prices <> '{}'::jsonb or auto_prices <> '{}'::jsonb)`,
  // Set when a finished job's workdir is gone from the agent's container, by
  // the abandon teardown or the workbench-job-sweep. Null = still on disk.
  `alter table workbench_jobs add column if not exists workspace_cleared_at timestamptz`,
  // Who an agent acts as on Google. Seeded from the old rule (owner column
  // wins, otherwise the shared org account) so existing agents do not change
  // identity at cutover. owner_user_id on agent_defs stays the legacy fallback
  // for a def that has no row yet; once a row exists it is advisory.
  `create table if not exists agent_principals (
     agent_model text primary key references agent_defs(model) on delete cascade,
     principal_kind text not null check (principal_kind in ('owner', 'org', 'agent')),
     principal_user_id uuid references users(id) on delete set null,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  `insert into agent_principals (agent_model, principal_kind, principal_user_id)
   select model,
          case when owner_user_id is not null then 'owner' else 'org' end,
          owner_user_id
   from agent_defs
   on conflict (agent_model) do nothing`,
  // The agent's own Google account, when principal_kind is 'agent'. Same
  // sealed-token shape as google_connections, keyed by the agent model.
  `create table if not exists agent_google_connections (
     agent_model text primary key references agent_defs(model) on delete cascade,
     google_sub text not null,
     email text,
     scope text not null default '',
     refresh_token_enc text,
     access_token_enc text,
     access_expires_at timestamptz,
     connected_by uuid references users(id) on delete set null,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // One-shot OAuth state → which agent the admin is connecting. The cookie
  // still carries the random token; this row is what binds it to a model.
  `create table if not exists agent_google_oauth_states (
     state text primary key,
     agent_model text not null references agent_defs(model) on delete cascade,
     created_at timestamptz not null default now()
   )`,
  // Executor identity, distinct from who approves. Existing rows are backfilled
  // from is_org before the column is required, so a queued owner draft does
  // not start executing as the org.
  `alter table google_pending_actions add column if not exists principal_kind text`,
  `update google_pending_actions
   set principal_kind = case when is_org then 'org' else 'owner' end
   where principal_kind is null`,
  `alter table google_pending_actions
     alter column principal_kind set default 'org',
     alter column principal_kind set not null`,
  `alter table google_pending_actions
     add constraint google_pending_principal_kind_check
     check (principal_kind in ('owner', 'org', 'agent'))`,
  // Docs an agent created. Updates to these are immediate; updates to a
  // human-owned doc queue. The file id is Drive's, not a Talaria uuid.
  `create table if not exists agent_created_google_docs (
     file_id text primary key,
     agent_model text not null,
     created_at timestamptz not null default now()
   )`,

  // ── Developer Agent (2026-09-24): one switch per agent replaces Workbench
  // off/auto/on, the profile registry, the harness pick, and the per-agent
  // effort models. Oh My Pi is the only harness, and the switch is the only
  // grant of the `workbench` MCP server (the registry ignores assignment and
  // team rows for it). Add-first: the retired columns (agent_defs.workbench,
  // workbench_profile, workbench_harness, workbench_models), the
  // workbench_profiles and workbench_harness_defs tables, and old workbench
  // grant rows stay in place, unread, so a rollback to the previous image
  // still boots. A later release drops them.
  `alter table agent_defs add column if not exists developer boolean not null default false`,
  // Carry over the agents that were set up to code: Workbench forced on, or
  // already holding a registry grant for the Workbench tools. 'auto' agents
  // start off: they had the sandbox by fit, but never the tools to use it.
  `update agent_defs set developer = true
     where workbench = 'on'
        or model in (
          select a.agent_model from mcp_server_agents a
          join mcp_servers s on s.id = a.server_id
          where s.name = 'workbench'
        )`,
  // TALA-81: a refused start is a queued start. `queued_at` is the FIFO
  // key (kept on re-queue so a job does not buy a new place in line),
  // `queued_reason` is the admission refusal the agent and job_status
  // both read. Cleared on promotion to started (queued_at stays for history).
  // AT THE END, not beside the workbench_jobs table it belongs to: MIGRATIONS
  // is append-only and the ledger is keyed by INDEX, so a statement wedged
  // mid-array renumbers every statement after it and a deployed instance
  // refuses to boot with `migration N changed after it was applied`. A fresh
  // database cannot see that (no ledger); the upgrade replay in ci.yml's
  // `migrations (replay + upgrade)` job is what does.
  `alter table workbench_jobs add column if not exists queued_at timestamptz`,
  `alter table workbench_jobs add column if not exists queued_reason text`,
  // Merge-to-testing is gone: the agent verb, the ticket button, the per-repo
  // testing branch and the merge stamp. Talaria's job ends at the pull request,
  // and how a branch is promoted or merged after that is the consuming
  // repository's own branch policy and CI, not a shape this product should
  // assume.
  //
  // ADD-FIRST, so no statement here. Two columns are now retired and unread —
  // `workbench_jobs.merged_testing_at` and `workbench_repo_flow.testing_branch`
  // — and they STAY, because the previous image's job wire still selects
  // merged_testing_at by name: dropping it now would leave a rollback unable to
  // read its own workbench_jobs table. Same call the developer-flag migration
  // above made for the columns it retired. A later release drops both.
  // Human sign-off is a MARK, not a move. Approving used to force the ticket
  // into the board's done column, which was routinely a lie — merges still
  // had to land, releases still had to ship. Approval now stamps this and
  // leaves the status alone, so a person moves the ticket to done when it
  // really is. The review queues read it to stop nagging about a ticket
  // somebody already signed off.
  `alter table tasks add column if not exists approved_at timestamptz`,
  // The Work view's session store. A work session is NOT a new table: it is a
  // conversation with kind='work', which buys the Plan idiom whole — members,
  // teams, presence, per-turn author labels, the read cursor, the SSE stream —
  // instead of a parallel set of all of them. The only thing a session has
  // that a plan does not is the document pane's memory, and that is this
  // column: the files pinned to the right pane, in pane order, each
  // `{ kind: 'google' | 'artifact', id, title?, mime? }`. Reopening a session
  // restores the pane it had, which is the whole reason it is stored per
  // session rather than per user. Default '[]' so every existing row (and
  // every chat, plan and research row that will never use it) reads as
  // "nothing pinned" without a backfill.
  // AT THE END, not beside the conversations table: MIGRATIONS is append-only
  // and keyed by INDEX — see the note above.
  `alter table conversations add column if not exists pinned_files jsonb not null default '[]'::jsonb`,
  // COMMENTS STOP BEING KB-ONLY. A work session's living document is an
  // artifact, and a surface where two people work on a document together needs
  // somewhere to say "this paragraph is wrong" — which until now existed only
  // for knowledge-base docs.
  //
  // The same table rather than a second one: a comment is a comment, and a
  // parallel `artifact_comments` would duplicate the thread shape, the resolve
  // rule, the quote and every route that reads them, then drift. `doc_id`
  // becomes nullable and `artifact_id` joins it, with a constraint that exactly
  // one is set — a row pointing at both, or at neither, is a bug this refuses
  // to store rather than one that renders somewhere strange.
  //
  // Existing rows all carry doc_id and none carries artifact_id, so the
  // constraint holds over the whole table the moment it is added.
  `alter table kb_comments alter column doc_id drop not null`,
  `alter table kb_comments add column if not exists artifact_id uuid references artifacts(id) on delete cascade`,
  `alter table kb_comments
     drop constraint if exists kb_comments_one_target`,
  `alter table kb_comments
     add constraint kb_comments_one_target
     check ((doc_id is null) <> (artifact_id is null))`,
  `create index if not exists kb_comments_artifact_idx on kb_comments(artifact_id, created_at)`,

  // ── Agent managers (2026-10-01): an agent is somebody's. `agents.manage`
  // stays the FLEET-wide gate (hire, endpoints, MCP servers, the role
  // library); who may change ONE agent — its identity, soul, skills, memory,
  // crons, secrets, MCP binds and lifecycle — is this table. Admins keep
  // reach over every agent, so a manager who leaves cannot take one with
  // them.
  `create table if not exists agent_managers (
     agent_id uuid not null references agent_defs(id) on delete cascade,
     user_id uuid not null references users(id) on delete cascade,
     added_by uuid references users(id) on delete set null,
     created_at timestamptz not null default now(),
     primary key (agent_id, user_id)
   )`,
  // The reverse lookup: "which agents does this person manage", asked on
  // every /agents view resolution and roster read.
  `create index if not exists agent_managers_user_idx on agent_managers(user_id)`,
  // Backfill, half one: a personal assistant belongs to its human, and that
  // was already recorded.
  `insert into agent_managers (agent_id, user_id)
   select d.id, d.owner_user_id from agent_defs d where d.owner_user_id is not null
   on conflict do nothing`,
  // Backfill, half two: every other agent starts managed by the admins who
  // could already change it, so the upgrade takes nothing away from anyone.
  // Admins added LATER are not written in — they hold reach by role.
  `insert into agent_managers (agent_id, user_id)
   select d.id, u.id from agent_defs d, users u
   where d.owner_user_id is null and u.role = 'admin'
   on conflict do nothing`,
  // CODING ACCOUNTS — a Developer Agent signing in to a coding-agent
  // subscription (Claude Pro/Max, ChatGPT Codex, Copilot, Gemini, …), one
  // account per service per agent, so its harness bills that account instead
  // of the org's Talaria gateway.
  //
  // Talaria is the custodian, not the sandbox: the credential seals here and
  // is served to the agent's omp over omp's auth-broker protocol, which makes
  // this instance the canonical REFRESHER too. That is why `credential_enc`
  // holds the whole credential (the refresh token included) rather than just
  // an access token — a broker that cannot refresh hands out a credential
  // that dies in hours.
  //
  // `provider` is the STORE id, which is not always the id the person signed
  // in through: `openai-codex-device` stores as `openai-codex`. The unique
  // index is over the store id, so "one account per service, per agent" holds
  // even when two login routes reach the same service — picking the device
  // flow instead of the browser flow replaces the account rather than
  // doubling it. `login_provider` keeps which door was used, for display and
  // for re-authentication.
  //
  // The identity columns are display material lifted out of the credential at
  // login (whose account is this? which org?) so the UI never has to unseal
  // anything to render the list. `identity_key` is omp's own dedupe key for
  // the row, so a re-login lands on the same account the harness already knew.
  `create table if not exists agent_coding_accounts (
     id bigserial primary key,
     agent_id uuid not null references agent_defs(id) on delete cascade,
     provider text not null,
     login_provider text not null,
     credential_enc text not null,
     identity_key text,
     email text,
     account_id text,
     org_id text,
     org_name text,
     is_primary boolean not null default false,
     expires_at timestamptz,
     authorized_at timestamptz,
     disabled_at timestamptz,
     disabled_cause text,
     created_by uuid references users(id) on delete set null,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  `create unique index if not exists agent_coding_accounts_service_idx
     on agent_coding_accounts(agent_id, provider)`,
  // One primary per agent, enforced rather than hoped for: with two plans
  // signed in, "which one runs a job that says nothing" must have exactly one
  // answer. A partial unique index says so in the schema, so a bad write
  // fails here instead of producing an agent whose default depends on row
  // order.
  `create unique index if not exists agent_coding_accounts_primary_idx
     on agent_coding_accounts(agent_id) where is_primary`,

  // Rate-limit blocks the HARNESS discovered and asked the broker to persist.
  // omp writes these through the broker so a 429 learned by one job is not
  // re-learned by the next; they are cache, not credentials, and a lost row
  // only costs one wasted upstream call. `block_scope` is '' for the
  // provider-wide block and a meter name (Codex `chat` / `spark`) otherwise,
  // which is why it is part of the key rather than nullable.
  `create table if not exists agent_coding_account_blocks (
     account_id bigint not null references agent_coding_accounts(id) on delete cascade,
     provider_key text not null,
     block_scope text not null default '',
     blocked_until_ms bigint not null,
     updated_at_ms bigint,
     primary key (account_id, provider_key, block_scope)
   )`,

  // The model override, per omp role, PER PLAN — where a plan is either one
  // of the agent's coding accounts or the Talaria gateway itself
  // (`account_id is null`). Keyed by plan rather than by agent because an
  // account IS a plan, and a plan is what carries a coherent set of models:
  // swapping which plan drives a job has to swap the whole set with it, not
  // leave `smol` pointing at the subscription that just ran out.
  //
  // THE GATEWAY IS A CHOICE, NOT JUST A FALLBACK. A row with a null
  // `account_id` is "run this role on the org's Talaria gateway, on this
  // model" — so an agent with subscriptions signed in can still be told to do
  // some or all of its coding work through the gateway, on models the org
  // picked. Nothing about signing an account in takes that away. Absent
  // entirely, a role falls back to its plan's `default` and then to the org's
  // Workbench model role, exactly as before this feature existed.
  //
  // That chain is the whole of "the oauth login overrides the default
  // configured gateway model": it moves the HARNESS's models, and the persona
  // driving the harness keeps the model its agent def configures, which this
  // table cannot touch.
  //
  // `nulls not distinct` is load-bearing: without it Postgres would treat
  // every gateway row as unique and happily store four `default` rows for the
  // gateway plan.
  `create table if not exists agent_coding_roles (
     agent_id uuid not null references agent_defs(id) on delete cascade,
     account_id bigint references agent_coding_accounts(id) on delete cascade,
     role text not null,
     model text not null,
     updated_at timestamptz not null default now()
   )`,
  `create unique index if not exists agent_coding_roles_plan_role_idx
     on agent_coding_roles(agent_id, account_id, role) nulls not distinct`,

  // The per-ticket pick. A person who has maxed out one plan mid-ticket wants
  // THIS ticket moved onto another one, without re-pointing the agent and
  // every other ticket with it — so the pin lives on the ticket and outranks
  // the agent's primary plan for the jobs that ticket starts.
  //
  // A null `account_id` pins the ticket to the Talaria gateway, which is how
  // "run this one through the gateway instead" is said on an agent whose
  // default is a subscription. No row at all is a different thing: no pin, so
  // the agent's own default decides.
  //
  // `model` is optional and overrides only the `default` role for this ticket
  // (the model on the invocation line); null means the plan's own default pick
  // stands. The other roles keep coming from the pinned plan, because a ticket
  // that borrows a plan borrows its subagent and planning models too.
  //
  // One row per ticket (re-pinning replaces), cascading from both sides: a
  // deleted ticket takes its pin, and an account signed out stops being
  // pinned anywhere rather than leaving tickets pointing at a credential the
  // broker will not serve.
  `create table if not exists task_coding_pins (
     task_id uuid primary key references tasks(id) on delete cascade,
     account_id bigint references agent_coding_accounts(id) on delete cascade,
     model text,
     pinned_by uuid references users(id) on delete set null,
     pinned_at timestamptz not null default now()
   )`,
  `create index if not exists task_coding_pins_account_idx
     on task_coding_pins(account_id)`,

  // The broker's snapshot generation, per agent.
  //
  // omp's auth-broker protocol is conditional-GET shaped: the client sends
  // `If-None-Match: "<generation>"` and expects a 304 while nothing has
  // changed. So the generation has to move on EVERY change to what the
  // snapshot contains — and the change that matters most is a revocation,
  // which removes a row rather than touching one. A timestamp derived from the
  // surviving rows cannot see that, and a counter bumped by hand from each
  // write path is a bug waiting for the next write path.
  //
  // So the database owns it. A trigger on the two tables the snapshot is built
  // from — the credentials and the rate-limit blocks, not the role picks,
  // which the snapshot does not carry — bumps the agent's revision on insert,
  // update and delete alike. Nothing in the application can forget to.
  //
  // No foreign key on `agent_id` on purpose: during a cascading delete of an
  // agent the trigger would otherwise race its own parent and fail the delete.
  // A leftover counter for a retired agent is one harmless row.
  `create table if not exists agent_coding_rev (
     agent_id uuid primary key,
     rev bigint not null default 1,
     updated_at timestamptz not null default now()
   )`,
  `create or replace function talaria_bump_coding_rev() returns trigger as $$
     declare aid uuid;
     begin
       if tg_table_name = 'agent_coding_accounts' then
         aid := coalesce(new.agent_id, old.agent_id);
       else
         select a.agent_id into aid from agent_coding_accounts a
           where a.id = coalesce(new.account_id, old.account_id);
       end if;
       if aid is not null then
         insert into agent_coding_rev (agent_id, rev) values (aid, 1)
           on conflict (agent_id) do update
           set rev = agent_coding_rev.rev + 1, updated_at = now();
       end if;
       return null;
     end;
   $$ language plpgsql`,
  `drop trigger if exists agent_coding_accounts_rev on agent_coding_accounts`,
  `create trigger agent_coding_accounts_rev
     after insert or update or delete on agent_coding_accounts
     for each row execute function talaria_bump_coding_rev()`,
  `drop trigger if exists agent_coding_blocks_rev on agent_coding_account_blocks`,
  `create trigger agent_coding_blocks_rev
     after insert or update or delete on agent_coding_account_blocks
     for each row execute function talaria_bump_coding_rev()`,

  // A person's own profile photo, separate from `picture` on purpose: Google
  // sign-in rewrites `picture` on every login, so an uploaded photo stored
  // there would vanish the next time its owner signed in. The upload is
  // claimed through PUT /api/me (owner, image type, 5 MB) and served to the
  // org by GET /api/users/{id}/avatar; a deleted upload clears the photo
  // rather than leaving a dangling id.
  `alter table users add column if not exists avatar_upload_id uuid references uploads(id) on delete set null`,
  // A person's status (📅 "In a meeting"): emoji 1–16 chars, text ≤ 100,
  // both optional, bounds enforced by PUT /api/me.
  `alter table users add column if not exists status_emoji text`,
  `alter table users add column if not exists status_text text`,

  // Emoji reactions on agent-DM (conversation) messages — the twin of
  // channel_message_reactions, which cannot hold them: its message_id
  // references channel_messages. Same columns, same key, and the actor is
  // the same identity (a person's email, else name). Deleting a message, or
  // the conversation that cascades its messages, takes its reactions.
  `create table if not exists message_reactions (
     message_id uuid not null references messages(id) on delete cascade,
     emoji text not null,
     actor text not null,
     actor_type text not null default 'user',
     created_at timestamptz not null default now(),
     primary key (message_id, emoji, actor)
   )`,

  // A person's job title ("Product designer"), shown under their name on the
  // Comms profile drawer: optional, ≤ 80 chars, trimmed and blank-clears in
  // PUT /api/me.
  `alter table users add column if not exists title text`,
  // THE SHADOW LEDGER — one row per baseline-vs-decision-model comparison.
  //
  // The decision port (api/crates/talaria-decide) is measured before it is
  // trusted: at a wired site, the existing code decides as it always did, and
  // the port is asked the same question in the background. Both answers land
  // here with the probability and the latency, and nothing reads the port's
  // answer to act on. A threshold is then chosen from observed traffic rather
  // than from a vendor's cookbook.
  //
  // `baseline` and `port_answer` are TEXT, not boolean, so the same table
  // serves a yes/no gate, a pick-one router and a how-much score without a
  // second shape. `agreed` is computed at write time by the site that knows
  // what agreement means for its own primitive.
  //
  // WHAT IS DELIBERATELY NOT HERE: the text that was judged. A ticket
  // message is somebody's words, and a comparison ledger is the wrong place
  // to accumulate them — `subject_ref` points at the row an operator can go
  // and read instead, under the permissions that row already has.
  `create table if not exists decide_shadow (
     id uuid primary key default gen_random_uuid(),
     site text not null,
     subject_ref text,
     baseline text not null default '',
     port_answer text,
     probability real,
     certainty real,
     calibrated boolean not null default false,
     provider text not null default '',
     model text,
     latency_ms integer,
     agreed boolean,
     created_at timestamptz not null default now()
   )`,
  `create index if not exists decide_shadow_site_idx on decide_shadow(site, created_at desc)`,
  // AGENT INITIATIVE, per room. An agent in a channel speaks when @mentioned;
  // with the decision port's `channel-speech` site switched on it may also
  // speak when a judgment says the message is for it. That global switch is
  // the deliberate act, and this column is the per-room escape hatch — a
  // room where unprompted agent speech is wrong (#announcements, a customer
  // channel) opts out without turning the capability off everywhere.
  //
  // DEFAULT TRUE, and the asymmetry is why: the site switch is off on every
  // install, so nothing changes until somebody turns it on with the warning
  // in front of them. Defaulting this to false as well would mean a second,
  // invisible step before the feature a person just enabled does anything.
  `alter table channels add column if not exists agent_initiative boolean not null default true`,
  // WHAT A DECISION COSTS, per judgment. These calls do not go through the
  // metered relay — a decision is not a conversation, and routing one through
  // would put guard passes and persona accounting on a yes/no — so they never
  // reach `usage_events` and the port's cost was invisible. The provider
  // reports billable tokens on the reply; this is where they land.
  //
  // NULL means NOT REPORTED, never zero: a classifier sidecar reports no usage
  // at all, and a zero there would make the site look free.
  //
  // `fanned` is how many judgments the one billed request answered, because a
  // fan-out's usage rides every answer it produced — splitting it per question
  // would invent a number, so the row carries the divisor instead.
  `alter table decide_shadow add column if not exists tokens_in integer`,
  `alter table decide_shadow add column if not exists tokens_out integer`,
  `alter table decide_shadow add column if not exists fanned integer`,
  // THE AGENT'S OWN PLAN for a conversation — what it decided to do, in order,
  // and which step it is on. Agents carry 86 tools and had no way to say what
  // they meant to do with them, so a multi-step request looked from the
  // outside like silence followed by an answer.
  //
  // ONE ROW PER CONVERSATION, replaced wholesale on every `todo` call. This is
  // scratch reasoning with the lifetime of one request, not a ticket list —
  // tickets are durable work a human signs off, and `plan_drafts` already
  // turns a conversation into them. Cascade-deleted with the conversation for
  // the same reason: the plan has no meaning without the thread it was for.
  //
  // AT THE END, not beside the conversations table: MIGRATIONS is append-only
  // and keyed by INDEX.
  `create table if not exists conversation_todos (
     conversation_id uuid primary key references conversations(id) on delete cascade,
     items jsonb not null default '[]'::jsonb,
     updated_by text,
     updated_at timestamptz not null default now()
   )`,
  // ── One Hermes session per conversation (2026-10-15). A chat turn reaches
  // the agent as a full-history /v1/chat/completions call, and Hermes derives
  // the session it files that call under from THIS turn's system prompt plus
  // the first user message. Talaria's system prompt moves between turns (the
  // handle note is conditional; the sender block changes per speaker in a
  // shared plan), so one Talaria conversation shatters into several Hermes
  // sessions — and Hermes' compaction, session_search and /compress each see a
  // fragment. A pinned agent is driven through Hermes' session API instead:
  // one session whose id IS the conversation id, one new message per turn,
  // Hermes holding the history.
  //
  // Per agent, off by default: for a pinned agent Talaria no longer sends the
  // transcript, so a message deleted or relayed on the Talaria side is not
  // mirrored into Hermes' copy until that is built. The switch is Talaria-side
  // only (which Hermes endpoint the next turn goes to), so it restarts nothing.
  `alter table agent_defs add column if not exists pinned_sessions boolean not null default false`,
  // The Hermes run that produced an assistant row, kept so a running turn can
  // be steered or stopped by the id Hermes knows it by — a stop today only
  // aborts the client read, and the run keeps going until it idles. Null for
  // every row from an unpinned agent and for every user row.
  `alter table messages add column if not exists hermes_run_id text`,
  // ── Which Hermes toolsets an agent does NOT get (2026-10-16). Hermes turns
  // every built-in toolset on by default and `agent.disabled_toolsets` is its
  // last word on availability, so naming a toolset here — and rendering it
  // into config.yaml — is the only way to take one off an agent's table.
  // Talaria already pins `todo` and `clarify` shut for every agent (its own
  // versions are the ones a person can see and answer); this column is the
  // operator's list ON TOP of that pair, and the first thing it governs is
  // `browser`: an agent that should not browse says so here. (Until
  // 2026-10-22 that also skipped a multi-minute Chromium install Talaria ran
  // after every roll; that step is gone, because Hermes v0.22.4 ships its
  // browser in the image.)
  //
  // jsonb and not text[]: the def wire carries the list as a JSON array and
  // the renderer merges it as one, so the column stores the shape both ends
  // already speak. Empty default — no agent loses a toolset by migrating.
  `alter table agent_defs add column if not exists disabled_toolsets jsonb not null default '[]'::jsonb`,
  // WHERE ONE PERSON KEEPS A CONVERSATION — pinned to the top of their rail,
  // filed under a group, held at a position they chose. Sessions accumulate
  // faster than anything else in the product and "newest activity first" was
  // the only shape they had, so the thread somebody returns to every morning
  // sinks under a dozen one-question chats by lunchtime.
  //
  // PER VIEWER, WHICH IS WHY IT IS A TABLE AND NOT THREE COLUMNS ON
  // `conversations`. Plans and work sessions are multiplayer: the owner and
  // every collaborator read the same thread from their own list, and what one
  // of them wants at the top is nobody else's business — a shared plan one
  // person lives in all week is another's background noise. Columns on the
  // conversation row would mean the first collaborator to tidy up rearranged
  // the owner's morning. The key is the pair, so a write only ever touches the
  // writer's own row and the list left-joins the one belonging to whoever is
  // asking.
  //
  // CASCADE ON BOTH SIDES: an arrangement has no meaning without the person
  // whose list it arranges or the thread it points at.
  //
  // AT THE END, not beside the conversations table: MIGRATIONS is append-only
  // and keyed by INDEX.
  `create table if not exists conversation_layout (
     user_id uuid not null references users(id) on delete cascade,
     conversation_id uuid not null references conversations(id) on delete cascade,
     pinned boolean not null default false,
     group_name text,
     position integer,
     updated_at timestamptz not null default now(),
     primary key (user_id, conversation_id)
   )`,
  // WHAT A THREAD IS WAITING ON. A cron created from the fleet page is the
  // agent's own job and reports nowhere; one created from a conversation is
  // that thread's standing request, so its turns have to come back into the
  // thread. This table is the only pointer that can carry them: jobs.json
  // lives inside the agent and knows nothing about Talaria's conversations,
  // and all a finished cron turn carries back out is the task id the
  // scheduler stamped on it (`cron:<job>:<execution>`).
  //
  // KEYED (agent_model, job_id), not by job id alone — a job id is unique
  // only within one agent's own jobs.json, so two agents can hand out the
  // same one. The model is how a conversation names its agent, and it is what
  // the agent's own authenticated call back carries.
  //
  // `name` and `schedule` are copies of what Hermes was told, so the list a
  // thread shows still reads when the container is down and the live half of
  // the answer is missing. Cascade-deleted with the conversation: a schedule
  // has no meaning without the thread it posts into.
  //
  // AT THE END, not beside the conversations table: MIGRATIONS is append-only
  // and keyed by INDEX.
  `create table if not exists conversation_schedules (
     agent_model text not null,
     job_id text not null,
     conversation_id uuid not null references conversations(id) on delete cascade,
     name text not null,
     schedule text not null,
     created_by uuid references users(id) on delete set null,
     created_at timestamptz not null default now(),
     primary key (agent_model, job_id)
   )`,
  // The thread's own question — "what did I schedule here" — reads by
  // conversation, which the (agent_model, job_id) key does not serve.
  `create index if not exists conversation_schedules_conversation_idx on conversation_schedules(conversation_id)`,
  // THE DIALS A RUN WAS STARTED WITH — effort, breadth and sources, each 1..3.
  // The mode is a preset over these three, so a run that set one of them is no
  // longer described by its mode alone: NULL means "the mode's preset", which
  // is every run that predates the column.
  `alter table research_runs add column if not exists dials jsonb`,
  // HOW MANY SUBAGENTS one agent may run at once. Delegation is the one agent
  // capability that multiplies itself — a child may delegate too — so without a
  // number somewhere, a single request can fan a managed box out into as many
  // concurrent sessions as the model feels like asking for. Hermes reads the
  // number from its config (`delegation.max_concurrent_children`), which the
  // fleet render writes from this column.
  //
  // DEFAULT 3: enough that delegation is useful out of the box, small enough
  // that nobody discovers the cap by running out of memory. 0 is a real
  // setting and means this agent delegates to nobody. NOT NULL so the renderer
  // never has to invent a number — the column always says what the fleet runs
  // on.
  `alter table agent_defs add column if not exists max_children integer not null default 3`,
  // ── MCP catalog mirror (2026-10-16) ─────────────────────────────────────
  // The marketplace used to query the official MCP registry LIVE on every
  // keystroke; the registry stalls for 10-30s at a time and its search is a
  // name-substring match, so "search is broken" was the honest description.
  // The catalog is now mirrored here by the scheduler (a full cursor walk once,
  // `updated_since` incrementals after) and searched with Postgres full text.
  // One row per registry name (latest version only); `entry` is the wire shape
  // the picker renders, the other columns exist for ranking and filtering.
  // `source` says where a row came from: 'registry' (the official feed),
  // 'curated' (a documented endpoint the registry lacks, e.g. GitHub), or
  // 'well-known' (a publisher's /.well-known/mcp.json).
  `create table if not exists mcp_library_entries (
     registry_name text primary key,
     source text not null default 'registry',
     title text not null,
     description text,
     domain text,
     domains text[] not null default '{}',
     tier smallint not null default 2,
     kind text not null default 'hosted',
     entry jsonb not null,
     registry_updated_at timestamptz,
     synced_at timestamptz not null default now(),
     search tsvector generated always as (
       setweight(to_tsvector('simple', coalesce(title, '')), 'A') ||
       setweight(to_tsvector('simple', coalesce(domain, '')), 'A') ||
       setweight(to_tsvector('simple', replace(replace(registry_name, '/', ' '), '.', ' ')), 'B') ||
       setweight(to_tsvector('simple', coalesce(description, '')), 'C')
     ) stored
   )`,
  `create index if not exists mcp_library_entries_search_idx on mcp_library_entries using gin (search)`,
  `create index if not exists mcp_library_entries_tier_idx on mcp_library_entries (tier, title)`,
  `create index if not exists mcp_library_entries_domains_idx on mcp_library_entries using gin (domains)`,
  // WHAT THE LAST DISCOVERY SAID about a registered server: {state, detail, at}
  // with state ok | auth-required | unreachable | error. The card reads it to
  // say "needs an API key" instead of "Discover tools" forever; null = never
  // probed.
  `alter table mcp_servers add column if not exists last_probe jsonb`,
  // Hosted servers registered through the api carried a jsonb \`null\` in
  // \`package\` (the insert bound Value::Null instead of SQL NULL), which read
  // as "is a package" to every \`is_some()\` check. The api now binds NULL and
  // reads \`null\` as none; this clears the rows already written.
  `update mcp_servers set package = null where package = 'null'::jsonb`,
  // ── MCP catalog liveness (2026-10-16) ───────────────────────────────────
  // The mirror holds every hosted entry the registry lists, and a good share
  // of them no longer answer: abandoned demos, expired tunnels, hosts that
  // 404. The \`mcp-library-liveness\` job POSTs one JSON-RPC initialize to each
  // and records what came back — ok | auth (alive, wants credentials) | dead
  // | unknown — so search can sink and hide the dead ones instead of offering
  // an install that cannot work. Null = never checked; the job takes those
  // first, then the oldest, which is what the index serves.
  `alter table mcp_library_entries add column if not exists live_state text`,
  `alter table mcp_library_entries add column if not exists live_checked_at timestamptz`,
  `alter table mcp_library_entries add column if not exists live_detail text`,
  `create index if not exists mcp_library_entries_live_idx on mcp_library_entries (live_checked_at nulls first)`,
  // ── MCP org headers, sealed (2026-10-16) ────────────────────────────────
  // The org-level headers an admin types into a server's Credentials form
  // (API keys, auth headers) were plaintext jsonb in \`headers\`. They now
  // live SecretBox-sealed here as one JSON object; the api writes
  // \`headers = '{}'\` beside every sealed value and seals the rows still
  // holding plaintext at boot (talaria-mcp org_headers::seal_legacy_headers).
  `alter table mcp_servers add column if not exists headers_sealed text`,
  // ── MCP catalog: the dead count's index (2026-10-16) ────────────────────
  // Search answers how many matches it hid as dead beside every page; the
  // dead rows are a small slice of ~42k, and this partial index lets that
  // count read only them instead of scanning the mirror per keystroke.
  `create index if not exists mcp_library_entries_dead_idx on mcp_library_entries (tier) where live_state = 'dead'`,
  // ── MCP health pass (2026-10-16) ────────────────────────────────────────
  // The hourly \`mcp-health\` job re-asks every external server and notifies
  // the admins when one goes from ok to down. \`health_state\` is what the
  // LAST HEALTH PASS saw — kept apart from \`last_probe\`, which a person's
  // Check now also writes, so a manual check cannot swallow the transition
  // the schedule exists to announce. Null = no pass has seen the server yet.
  `alter table mcp_servers add column if not exists health_state text`,
  // An OAuth grant the provider refused to refresh. The token row itself is
  // deleted on that refusal (it is what forces the reconnect), so the flag
  // lives beside it, keyed the same way: Settings → Connections reads it to
  // say Reconnect instead of Connect, and the server card reads the org's
  // as the \`reconnect\` probe state. Read only together with the absence of
  // tokens; a fresh sign-in makes it moot and the next pass deletes it.
  `create table if not exists mcp_oauth_reconnect (
    server_id uuid not null references mcp_servers(id) on delete cascade,
    subject text not null,
    detail text not null,
    flagged_at timestamptz not null default now(),
    primary key (server_id, subject)
  )`,
  // ── MCP gateway call record (2026-10-16) ────────────────────────────────
  // One row per tools/call the gateway answers — and per refusal — so "which
  // agent called which tool, how often, did it fail" has an answer that is
  // not a log grep. Who (agent, the acting human on a personal assistant),
  // where (server id + name: the name survives the server's deletion), what
  // (tool), how (outcome ok | error | denied | not_connected | upstream_error
  // | spend_error, the HTTP status answered, latency) and the error sentence
  // capped at 300 chars. NEVER arguments, results, headers or tokens. Written
  // off the hot path by talaria-mcp calls.rs; pruned past app_settings
  // \`mcp_calls_retention_days\` (default 30) by the \`mcp-calls-prune\` job.
  `create table if not exists mcp_tool_calls (
     id bigserial primary key,
     at timestamptz not null default now(),
     server_id text not null,
     server_name text not null,
     agent text not null,
     user_id text,
     method text not null,
     tool text,
     outcome text not null,
     status smallint,
     latency_ms integer,
     error text
   )`,
  // The admin list reads newest first, whole or per server or per agent; the
  // prune deletes oldest first. Three indexes, one per read.
  `create index if not exists mcp_tool_calls_at_idx on mcp_tool_calls (at desc)`,
  `create index if not exists mcp_tool_calls_server_idx on mcp_tool_calls (server_id, at desc)`,
  `create index if not exists mcp_tool_calls_agent_idx on mcp_tool_calls (agent, at desc)`,
  // ── Blueprints (2026-10-16) ─────────────────────────────────────────────
  // THE ASKS SOMEBODY SENDS AGAIN. A person's useful prompts lived in their
  // own notes app: the composer could hold one message and remember nothing,
  // so the standing ask — the weekly rollup, the review checklist, the shape
  // of a brief — got retyped from memory every time, a little differently
  // each time. A blueprint is that text saved under a name, pasted into the
  // composer and sent.
  //
  // `owner_user_id` NULL MEANS SHARED, which is the whole access model in one
  // column: a row with an owner belongs to that person and nobody else reads
  // it, and a row with no owner is the org's, readable by every member and
  // writable only with `templates.manage` — the permission that already
  // governs the org-wide skeletons everyone starts from. Two tables would
  // have meant two reads, two routes and a move operation; one nullable
  // owner means the list is one query and sharing is one UPDATE.
  //
  // CASCADE on the owner: a personal blueprint has no meaning without the
  // person whose it was, and promoting it to the org on their way out would
  // publish private notes. A shared row has no owner to lose.
  //
  // `surface` is which composer offers it ('work' today), and `sort` is the
  // hand-order a picker shows; both carry defaults so a blueprint created
  // from a name alone already sits somewhere.
  //
  // NOT templates: a template is a document skeleton an agent fills under
  // guidance, resolved through a chain of bindings. A blueprint is the
  // message a person sends. Same word in English, different rows.
  `create table if not exists blueprints (
     id uuid primary key default gen_random_uuid(),
     name text not null,
     body text not null default '',
     owner_user_id uuid references users(id) on delete cascade,
     surface text not null default 'work',
     sort integer not null default 0,
     created_by text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // The only read there is: "mine plus the shared ones, in picker order".
  // owner_user_id leads because the WHERE clause is on it (the caller's id OR
  // null), and sort/name follow because the ORDER BY never varies.
  `create index if not exists blueprints_owner_idx on blueprints(owner_user_id, sort, name)`,
  // ── The run plane's correctness fixes (2026-10-20) ──────────────────────
  // ONE LIVE RAG REPAIR PER KIND. The admin "rebuild the index" button spawned
  // its start detached and checked for a running twin with a plain read, so
  // two clicks (or two instances) could start two reindexes: the second drops
  // the collection the first is refilling, and the bookkeeping then says a
  // document is indexed at a point that no longer exists. A partial unique
  // index is the only check two inserts cannot both pass.
  `create unique index if not exists runs_one_live_per_kind on runs (kind)
     where state in ('queued', 'running', 'awaiting')
       and kind in ('rag-reindex', 'rag-backfill')`,
  // DRIVERS THAT DIED HOLDING THE RUN, apart from drivers that entered it.
  // `attempt` counts every re-entry of a running row (the work session's
  // "a turn was owed when the driver went away" signal rides on it), while
  // `max_attempts` was meant to bound CRASHES — and a clean hand-over (a
  // rolling deploy's drain, one Redis blip) was being counted as one. Three
  // deploys killed an expedition as "gave up". A clean release now moves the
  // row back to queued, and only a claim that finds it still running — the
  // previous driver never released — counts here.
  `alter table runs add column if not exists crashes integer not null default 0`,
  // A STOPPED WORK SESSION STAYS STOPPED. The stop button cancelled the live
  // session and recorded nothing the dispatcher reads, so the 60s redispatch
  // sweep opened a fresh session on the same ticket and agent five minutes
  // later, up to twenty-five times. One row per (ticket, agent) says "a
  // person stopped this"; the next human status move on the ticket clears
  // it (the dispatcher checks the ticket's activity after the block).
  `create table if not exists work_dispatch_blocks (
     task_id uuid not null references tasks(id) on delete cascade,
     agent_model text not null,
     blocked_by text not null,
     created_at timestamptz not null default now(),
     primary key (task_id, agent_model)
   )`,
  // A WORKCHAIN STEP CANNOT WIRE TO ITSELF. The positions PATCH stored a
  // self-edge when a taskId appeared twice in the sent order, and a self-edge
  // blocks its own step forever. Rows that already carry one are deleted
  // first (the constraint cannot be added over them); each was a step wired
  // to itself, which no reader could ever satisfy.
  `-- deliberate: a self-edge is an invalid row — the step it names blocks on itself and
   -- nothing can ever satisfy it. The CHECK that follows refuses the next one.
   delete from task_workchain_edges where from_step = to_step`,
  `alter table task_workchain_edges
     add constraint task_workchain_edges_no_self_check check (from_step <> to_step)`,
  // WHEN THE AGENT LAST WROTE A DOC IT CREATED. An agent may replace the body
  // of a doc it made without a card until a person edits it. Drive's
  // `lastModifyingUser.me` catches another person; it cannot catch the owner
  // editing their own assistant's doc from the same account (the token
  // holder, which Drive cannot tell from the agent). This stamp can: a Drive
  // `modifiedTime` later than the agent's own last write means somebody
  // else's hand was on the doc, and the replace queues. Null on rows from
  // before the column — those fall back to the `me` flag alone until the
  // agent's next write stamps them.
  `alter table agent_created_google_docs
     add column if not exists last_agent_write_at timestamptz`,
  // ── Toolset vocabulary: Hermes' own switches only (2026-10-22) ──────────
  // The governed toolset list carried Hermes composites (safe, debugging,
  // search), a posture (coding) and GUI-only surfaces (project, desktop_ui).
  // Hermes disables tool by tool, so a closed composite closed its MEMBERS
  // while their own rows read open, and the other three closed nothing on an
  // API-server agent. The list is now Hermes' CONFIGURABLE_TOOLSETS; a stored
  // retired name becomes the governed names it closed (search reads as web,
  // the stricter of the two), so the editor shows what the agent really has
  // and nothing that was closed opens. The api expands the same names on
  // read and write for anything this misses (the env twin, an older tab).
  `-- deliberate: rewrites agent_defs.disabled_toolsets in place, expanding retired toolset
   -- names into the governed names they closed; what Hermes closes stays the same or stricter.
   update agent_defs d set disabled_toolsets = (
     select coalesce(jsonb_agg(m.name order by m.first), '[]'::jsonb)
     from (
       select x.name, min(x.pos) as first
       from (
         select e.ord * 10 + u.ord as pos, u.name
         from jsonb_array_elements_text(d.disabled_toolsets) with ordinality as e(raw, ord)
         cross join lateral unnest(case e.raw
             when 'debugging' then array['terminal', 'web', 'file']
             when 'safe' then array['web', 'vision', 'image_gen']
             when 'search' then array['web']
             when 'coding' then array[]::text[]
             when 'project' then array[]::text[]
             when 'desktop_ui' then array[]::text[]
             else array[e.raw] end) with ordinality as u(name, ord)
       ) x
       group by x.name
     ) m
   )
   where jsonb_typeof(d.disabled_toolsets) = 'array'
     and d.disabled_toolsets ?| array['debugging', 'safe', 'search', 'coding', 'project', 'desktop_ui']`,
  `-- deliberate: the org-wide toolset floor gets the same expansion; it is stored sorted and
   -- without the todo/clarify pair, so the rewrite keeps both properties.
   update app_settings s set value = (
     select coalesce(jsonb_agg(m.name order by m.name), '[]'::jsonb)
     from (
       select distinct u.name
       from jsonb_array_elements_text(s.value) as e(raw)
       cross join lateral unnest(case e.raw
             when 'debugging' then array['terminal', 'web', 'file']
             when 'safe' then array['web', 'vision', 'image_gen']
             when 'search' then array['web']
             when 'coding' then array[]::text[]
             when 'project' then array[]::text[]
             when 'desktop_ui' then array[]::text[]
             else array[e.raw] end) as u(name)
       where u.name not in ('todo', 'clarify')
     ) m
   ), updated_at = now()
   where s.key = 'agents.mandatory_disabled_toolsets'
     and jsonb_typeof(s.value) = 'array'
     and s.value ?| array['debugging', 'safe', 'search', 'coding', 'project', 'desktop_ui']`,
  // ── Skills marketplace: Hermes' official index, mirrored (2026-10-22) ───
  // The marketplace scraped a third-party site's HTML for a ranked list of
  // repos. Hermes publishes its own skills index (the JSON its own skills
  // search reads, rebuilt daily): one row per skill with its source, trust
  // level and GitHub location. The skills-index-refresh job mirrors the rows
  // Talaria can install into this table and the picker searches it here.
  // identifier is Hermes' own and the install's only input; path is the
  // skill directory inside repo (exact = false marks a skills.sh slug the
  // index never resolved, found by name at fetch time); rank is the index's
  // own order, which lists Hermes' official skills first. (Since 2026-11-21
  // rank is the row's position on the day it arrived, read only by older
  // releases: the listing sorts by source and name, as Hermes builds the
  // index, so a skill added mid-list rewrites no other row.)
  `create table if not exists skills_index_entries (
     identifier text primary key,
     name text not null,
     description text not null default '',
     source text not null,
     trust_level text not null default 'community',
     repo text not null,
     path text not null default '',
     exact boolean not null default true,
     tags jsonb not null default '[]'::jsonb,
     rank integer not null default 0,
     synced_at timestamptz not null default now(),
     search tsvector generated always as (
       setweight(to_tsvector('simple', coalesce(name, '')), 'A') ||
       setweight(to_tsvector('simple', tags), 'B') ||
       setweight(to_tsvector('simple', replace(replace(repo, '/', ' '), '-', ' ')), 'B') ||
       setweight(to_tsvector('simple', coalesce(description, '')), 'C')
     ) stored
   )`,
  `create index if not exists skills_index_entries_search_idx on skills_index_entries using gin (search)`,
  `create index if not exists skills_index_entries_rank_idx on skills_index_entries (rank)`,
  // ── Every agent call is metered at the relay (2026-10-22) ──────────────
  // THE CONVERSATION A CALL BELONGS TO. Hermes stamps every LLM call it makes
  // with `x-talaria-session` (the rendered `providers.talaria`
  // `session_affinity_header`): the main loop, compression, titles, vision,
  // a delegated subagent (its parent's key) and a cron (`cron_<job id>`).
  // The relay books one row per upstream call and keeps that key on it, so a
  // cron's spend is per job and a turn's rows can be joined to the flow that
  // drove it. Null on rows from before, on operator keys, and on an agent
  // call made outside any conversation.
  `alter table usage_events add column if not exists affinity_key text`,
  `create index if not exists usage_events_affinity_idx
     on usage_events (agent_model, affinity_key) where affinity_key is not null`,
  // WHICH FLOW A KEY BELONGS TO. The chat transport writes one row per key
  // a Talaria-driven turn runs under — a pinned conversation's id, a work
  // session's run id, the completions arm's `X-Hermes-Session-Id` — and the
  // relay copies `source`/`ref_id`/`task_id` from it onto every row it books
  // under that key. This replaced the flow-level ledger rows (one per turn,
  // from Hermes' main-loop counters) and the Redis turn register that made
  // the relay skip every call while a turn was open.
  `create table if not exists usage_attributions (
     agent_model text not null,
     affinity_key text not null,
     source text not null,
     ref_id uuid,
     task_id uuid,
     updated_at timestamptz not null default now(),
     primary key (agent_model, affinity_key)
   )`,
  // WHICH CONVERSATION A HERMES KEY NAMES. On v0.22 the key Hermes stamps on
  // a Talaria-driven turn's calls is its own digest (`gwk_…`) of the session's
  // route, computable only inside Hermes. The agent's talaria-events plugin
  // reads it at the start of each turn and reports it with the conversation's
  // own id (POST /api/agents/affinity); the relay follows this row to the
  // conversation's `usage_attributions` row.
  `create table if not exists usage_affinity_keys (
     agent_model text not null,
     affinity_key text not null,
     conversation_key text not null,
     updated_at timestamptz not null default now(),
     primary key (agent_model, affinity_key)
   )`,
  // TALARIA'S OWN ENTRY LEAVES `gateway_unmetered_keys`. Every render used to
  // force the personas' fleet-wide key (`fleet-gateway`) onto that list, so
  // the relay would skip the calls a chat flow ledgered as one row. No flow
  // ledgers an agent's spend now, and that key is still what agents run on
  // for a render whose per-agent keys could not be minted. Left on the list,
  // those calls would be booked nowhere. Only that one entry goes; an
  // operator's own entries stand. The relay reads this key through its 15s
  // hot-settings window, which bounds how long a running api serves the old
  // list after boot.
  `update app_settings
     set value = coalesce((
       select jsonb_agg(v)
       from jsonb_array_elements(value) as t(v)
       where v #>> '{}' <> 'fleet-gateway'
     ), '[]'::jsonb),
     updated_at = now()
   where key = 'gateway_unmetered_keys'
     and jsonb_typeof(value) = 'array'
     and value @> '["fleet-gateway"]'::jsonb`,
  // ── The workbench's PR and repo-request fixes (2026-10-22) ──────────────
  // THE PR A JOB OPENED, BY NUMBER. finish_job returned prNumber and kept
  // only the URL, so pr_status and a revise round (which reuses the open PR
  // instead of asking GitHub for a second one) had to parse it back out.
  // Null on older rows; readers fall back to the URL.
  `alter table workbench_jobs add column if not exists pr_number bigint`,
  // WHAT A REPO REQUEST ASKS FOR, AND WHO IT IS FOR. `visibility` is what
  // the approval creates (private unless the agent or the approver says
  // public); `app_slug` names the Talaria app the repo will hold, when it
  // will; `responsible_user_id` is the human the agent answered to when it
  // asked (the attribution ladder), so a repo minted for an agent has a
  // person behind it; `decision_note` is the approver's reason, which a
  // rejection also posts on the requesting ticket and list_repos reports.
  `alter table workbench_repo_requests add column if not exists visibility text not null default 'private'`,
  `alter table workbench_repo_requests add column if not exists app_slug text`,
  `alter table workbench_repo_requests
     add column if not exists responsible_user_id uuid references users(id) on delete set null`,
  `alter table workbench_repo_requests add column if not exists decision_note text`,
  // WHY AN APP'S MCP SERVER IS NOT SERVING. An app that is turned off, fails
  // its build or loses its mcp.ts used to have its server row DELETED, and the
  // delete cascaded every agent assignment, team grant and user grant on it:
  // a build that broke for an hour cost an admin every grant they had made.
  // Now the row stays and this column says why it is off; agents stop
  // carrying it, and it serves again, grants intact, when the app does.
  // Written only by talaria-apps `sync_app_mcp_servers`. Kept apart from
  // `enabled`, which is the admin's own switch and which the sync no longer
  // touches on an existing row. Null = serving (always null for a non-app row).
  `alter table mcp_servers add column if not exists app_off text`,
  // WHERE EACH INSTALLED APP'S CODE CAME FROM, AND WHICH COMMIT RUNS. Install
  // from git records the repository (host + path), the ref asked for (null =
  // the default branch) and the commit fetched; update moves sha and keeps
  // the commit it replaced in previous_sha (the tree apps/.<slug>.prev
  // holds). secret names the workspace secret a host other than the GitHub
  // connection's is read with — a name, never a value. Written only by
  // talaria-apps (install_app, update_app, uninstall_app); replaces the
  // apps_installed setting, which kept a URL and a time and no commit.
  `create table if not exists app_sources (
     slug text primary key,
     url text not null,
     host text not null,
     repo text not null,
     git_ref text,
     sha text,
     previous_sha text,
     secret text,
     installed_at timestamptz not null default now(),
     installed_by text,
     updated_at timestamptz not null default now(),
     updated_by text
   )`,
  // ── App triggers (2026-10-26) ─────────────────────────────────────────────
  // WHEN EACH SCHEDULED TRIGGER WAS ARMED, AND THE LAST MINUTE IT FIRED FOR.
  // One row per `cron` trigger of an enabled app with a ready build, written
  // only by talaria-app-triggers' tick: a trigger seen for the first time is
  // armed now, so installing a nightly job at noon does not fire the 3am it
  // "missed"; a changed schedule (an update) re-arms; a row whose app was
  // disabled, failed or uninstalled is deleted, so turning it back on re-arms
  // rather than catching up. `last_due_at` is the claim: an instance fires a
  // minute only by moving it forward, so two api processes never fire one
  // minute twice.
  `create table if not exists app_trigger_state (
     app_slug text not null,
     trigger_id text not null,
     cron text not null,
     armed_at timestamptz not null default now(),
     last_due_at timestamptz,
     primary key (app_slug, trigger_id)
   )`,
  // EVERY RUN OF AN APP'S TRIGGER: what started it (a schedule's minute, or a
  // platform event and its ids), how it went, and the app's own sentence or
  // the error. Manage → Apps shows each trigger's latest runs from here. A
  // run is queued, then running while the app host runs the handler, then
  // ok, failed or skipped (the app was turned off before it ran). `due_at`
  // is the schedule's minute, unique per trigger as a second guard against a
  // double fire; null for an event's run. Kept two weeks; an uninstalled
  // app's go with it.
  `create table if not exists app_trigger_runs (
     id uuid primary key default gen_random_uuid(),
     app_slug text not null,
     trigger_id text not null,
     kind text not null check (kind in ('cron', 'event')),
     event text,
     payload jsonb not null default '{}'::jsonb,
     due_at timestamptz,
     state text not null default 'queued' check (state in ('queued', 'running', 'ok', 'failed', 'skipped')),
     queued_at timestamptz not null default now(),
     started_at timestamptz,
     finished_at timestamptz,
     detail text,
     error text,
     attempts integer not null default 0
   )`,
  `create unique index if not exists app_trigger_runs_due_idx
     on app_trigger_runs (app_slug, trigger_id, due_at) where due_at is not null`,
  `create index if not exists app_trigger_runs_recent_idx
     on app_trigger_runs (app_slug, trigger_id, queued_at desc)`,
  `create index if not exists app_trigger_runs_open_idx
     on app_trigger_runs (queued_at) where state in ('queued', 'running')`,
  // ── Plugins: installed apps an agent maintains (2026-10-26) ─────────────
  // A PLUGIN is an installed app with people and an agent behind it: the
  // Developer Agent that maintains it, the user it was built for, and the
  // board the ticket that started it lives on (where maintenance tickets
  // go). Where its code comes from is NOT repeated here: repo, ref and the
  // installed commit are the app's `app_sources` row, and this row goes with
  // it when the app is uninstalled. `git_host_id` names the git host ('github'
  // today; the git-host registry fills it in later). `update_policy` is the
  // admin's: 'approve' (every update waits for an admin) or 'auto'. Written
  // only by talaria-plugins.
  `create table if not exists plugins (
     app_slug text primary key references app_sources(slug) on delete cascade,
     git_host_id text,
     maintainer_agent_id uuid references agent_defs(id) on delete set null,
     owner_user_id uuid references users(id) on delete set null,
     board_id uuid references boards(id) on delete set null,
     task_id uuid references tasks(id) on delete set null,
     update_policy text not null default 'approve' check (update_policy in ('approve', 'auto')),
     created_by text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // AN AGENT ASKS FOR ITS APP TO BE INSTALLED (`request_app_install`), and an
  // admin decides. Approval installs and nothing more: enabling the app and
  // granting its surfaces stay admin steps. `result` is the sentence the
  // decision left on the ticket (the install's outcome or its error);
  // `status` is pending | approved | failed | rejected.
  `create table if not exists app_install_requests (
     id uuid primary key default gen_random_uuid(),
     agent_id uuid not null references agent_defs(id) on delete cascade,
     agent_model text not null,
     repo text not null,
     url text not null,
     git_ref text,
     why text not null default '',
     task_id uuid references tasks(id) on delete set null,
     board_id uuid references boards(id) on delete set null,
     owner_user_id uuid references users(id) on delete set null,
     status text not null default 'pending',
     decided_by text,
     decision_note text,
     result text,
     app_slug text,
     installed_sha text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // WHETHER A REPO TALARIA CREATED HAS ITS DEFAULT BRANCH PROTECTED. The
  // approver chooses (on by default); `protected` is what GitHub answered
  // (null: not asked, or approved before the choice existed) and
  // `protection_note` says why it is not, when it is not.
  `alter table workbench_repo_requests add column if not exists protected boolean`,
  `alter table workbench_repo_requests add column if not exists protection_note text`,
  // ── Plugin upkeep: the maintenance pass in the workbench job sweep ──────
  // WHAT THE PASS LAST SAW OF A PLUGIN, so a change it reports is reported
  // once: `okHost` is the host build the app last built on (a later failure
  // on another host build is a break after the host upgrade), `bands` the
  // plugin's harness columns in Models → Fitness at the last pass (a worse
  // band is an eval regression). Written only by talaria-plugins.
  `alter table plugins add column if not exists upkeep jsonb not null default '{}'::jsonb`,
  // EACH OPEN PR ON A PLUGIN'S REPO, as the pass last read it. The two
  // `*_signalled` markers are what was already reported to the maintainer —
  // the head commit whose checks failed, the change request by when it was
  // submitted — so the same failure never wakes the agent twice, and a fix
  // pushed under a standing change request does not wake it either.
  // `update_named` marks a merged PR an update approval has already named.
  `create table if not exists plugin_pr_watch (
     app_slug text not null references plugins(app_slug) on delete cascade,
     pr_number bigint not null,
     head_sha text,
     state text not null default 'open',
     checks text,
     review text,
     checks_signalled text,
     review_signalled text,
     update_named boolean not null default false,
     task_id uuid references tasks(id) on delete set null,
     seen_at timestamptz not null default now(),
     primary key (app_slug, pr_number)
   )`,
  // AN UPDATE WAITING FOR AN ADMIN (the `app_update` approval), raised when a
  // plugin's branch moves past the installed commit. One open per plugin —
  // it follows the branch while it waits. `status` is pending | updating |
  // applied | failed | rejected | superseded; an `auto` plugin's updates are
  // recorded here already decided (`decided_by` 'auto'), so a commit that
  // failed to apply is not retried every ten minutes.
  `create table if not exists app_update_requests (
     id uuid primary key default gen_random_uuid(),
     app_slug text not null references plugins(app_slug) on delete cascade,
     target_sha text not null,
     git_ref text,
     prs jsonb not null default '[]'::jsonb,
     status text not null default 'pending',
     decided_by text,
     decision_note text,
     result text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  `create unique index if not exists app_update_requests_one_open
     on app_update_requests (app_slug) where status in ('pending', 'updating')`,
  // THE TICKETS THE PASS FILED, and the "Request a change" tickets people
  // filed, per plugin. The pass files at most one OPEN ticket per plugin per
  // kind (build_failed, host_upgrade, eval_regression); change_request is a
  // person's and is never deduplicated.
  `create table if not exists plugin_notices (
     id uuid primary key default gen_random_uuid(),
     app_slug text not null references plugins(app_slug) on delete cascade,
     kind text not null,
     task_id uuid references tasks(id) on delete set null,
     detail text not null default '',
     created_by text,
     created_at timestamptz not null default now()
   )`,
  `create index if not exists plugin_notices_by_kind on plugin_notices (app_slug, kind)`,
  // THE MARKETPLACE CATALOGS, a list the operator fills (talaria-apps
  // `catalog`). Discover read ONE url, `apps_catalog_url`, defaulting to
  // Outcrop's registry. The insert below moves that url in as the first row —
  // or, with none set, seeds Outcrop's registry — so no install loses what its
  // Discover tab showed. It is the ONLY place a catalog is ever added for the
  // operator: no code re-seeds, so an operator who removes every catalog gets
  // an empty Discover tab that says so. The old setting is left where it was
  // and nothing reads it.
  `create table if not exists app_catalogs (
     id uuid primary key default gen_random_uuid(),
     name text not null,
     url text not null unique,
     enabled boolean not null default true,
     position integer not null default 0,
     created_by text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  `insert into app_catalogs (name, url, position, created_by)
   select case when c.url = 'https://raw.githubusercontent.com/outcrop-labs/talaria-apps/main/index.json'
               then 'Outcrop Labs'
               else coalesce(nullif(split_part(split_part(c.url, '://', 2), '/', 1), ''), 'Catalog') end,
          c.url, 0, 'migration'
     from (select coalesce(
             (select nullif(btrim(value #>> '{}'), '') from app_settings
               where key = 'apps_catalog_url' and jsonb_typeof(value) = 'string'),
             'https://raw.githubusercontent.com/outcrop-labs/talaria-apps/main/index.json') as url) c
    where not exists (select 1 from app_catalogs)`,
  // ── The Hermes thread a conversation's completions turns open on ────────
  // Hermes files a header-less /v1/chat/completions turn under a session it
  // derives from the turn's opening (the system rows and the first user
  // message), so a conversation keeps one derived session for life. When the
  // agent dies mid-turn, v0.22 fences that session's head as `unknown` and
  // refuses every later turn on it, keeping each refusal queued behind it.
  // The gateway's repair sends the refused turn again with one more system
  // row in its opening (talaria-gateway `fleet_chat::Thread`), which lands it
  // on a fresh derived session, and this is the number in that row: 0 is the
  // opening as Talaria sends it, so every conversation that never lost a
  // turn keeps the session it always had. Kept here so the conversation's
  // next turn opens on the fresh session instead of being refused once more.
  //
  // AT THE END, not beside the conversations table: MIGRATIONS is append-only
  // and keyed by INDEX.
  `alter table conversations add column if not exists hermes_epoch integer not null default 0`,
  // A THREAD SCHEDULE'S QUIET RUNS. The cron prompt tells an agent to answer
  // exactly [SILENT] when there is nothing new, and Hermes then skips its own
  // delivery; Talaria's two roads for a thread schedule's report (the
  // talaria-events push and the cron-output pull) see the text before or
  // without that decision, so they read the sentinel themselves, land no
  // message, and record the run here as delivered silent. The pull reads
  // these rows as "already delivered", exactly like a message row, so a quiet
  // run is never taken for a report the push lost.
  //
  // KEYED (conversation_id, run_key): run_key is what the two roads dedupe
  // on, the Hermes session id, or the push's own marker when the plugin sent
  // no session. job_id serves the pull's window check for those. Rows older
  // than the pull's look-back can never be consulted again; the pull drops
  // them each pass (created_at index). Cascade-deleted with the thread.
  //
  // AT THE END: MIGRATIONS is append-only and keyed by INDEX.
  `create table if not exists cron_silent_runs (
     conversation_id uuid not null references conversations(id) on delete cascade,
     run_key text not null,
     job_id text not null,
     agent_model text not null,
     via text not null,
     created_at timestamptz not null default now(),
     primary key (conversation_id, run_key)
   )`,
  `create index if not exists cron_silent_runs_created_idx on cron_silent_runs (created_at)`,
  // ── Git hosts: the git providers an operator chose (2026-10-27) ─────────
  // OPERATORS CHOOSE THEIR PROVIDERS. Each row is one git host Talaria works
  // repositories on (talaria-git-hosts): a kind with an adapter ('github' —
  // github.com or an Enterprise Server — or 'forgejo', which serves Gitea
  // too), a display name, the web origin git and the credential helper name
  // it by (one row per origin), an optional REST origin override, the orgs
  // agents may ask for new repositories under, and `auth`. A GitHub row's
  // `auth` is its App / PAT config with the secrets SEALED (the shape
  // `app_settings.github_config` held); every other kind names a workspace
  // secret there (`{"secret": "<name>"}`) and the token stays in the secret
  // store. `id` is the short slug the workbench tables reference.
  `create table if not exists git_hosts (
     id text primary key check (id ~ '^[a-z0-9][a-z0-9-]{0,39}$'),
     kind text not null check (kind in ('github', 'forgejo')),
     name text not null,
     base_url text not null,
     api_url text,
     auth jsonb not null default '{}'::jsonb,
     repo_creation_orgs text[] not null default '{}',
     created_by text,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  // EXISTING INSTALLS KEEP WORKING WITH NO OPERATOR ACTION: the one GitHub
  // connection becomes the `github` row — its sealed config moved as is, its
  // repo-creation orgs into the column — and a fresh install gets the same
  // row unconfigured, which is what the GitHub panel always showed before it
  // was connected. An operator who works only elsewhere removes it.
  `insert into git_hosts (id, kind, name, base_url, auth, repo_creation_orgs)
   select 'github', 'github', 'GitHub', 'https://github.com',
          coalesce((select case when jsonb_typeof(value) = 'object' then value - 'repoCreationOrgs' end
                      from app_settings where key = 'github_config'), '{}'::jsonb),
          coalesce((select array(select jsonb_array_elements_text(value -> 'repoCreationOrgs'))
                      from app_settings where key = 'github_config'
                       and jsonb_typeof(value -> 'repoCreationOrgs') = 'array'), '{}')
   on conflict (id) do nothing`,
  // The credential lives in exactly one place: the row now holds it.
  `delete from app_settings where key = 'github_config'`,
  // EVERY WORKBENCH ROW THAT NAMES A REPO NAMES ITS HOST — the same owner/name
  // on two hosts is two repositories. Backfilled to the `github` row (every
  // repo before the registry was on GitHub), then the default is dropped: a
  // new row says which host it means.
  `alter table workbench_repos add column if not exists host_id text not null default 'github' references git_hosts(id)`,
  `alter table workbench_repos alter column host_id drop default`,
  `alter table workbench_repos drop constraint if exists workbench_repos_pkey`,
  `alter table workbench_repos add constraint workbench_repos_pkey primary key (agent_id, host_id, repo)`,
  `alter table workbench_repo_flow add column if not exists host_id text not null default 'github' references git_hosts(id)`,
  `alter table workbench_repo_flow alter column host_id drop default`,
  `alter table workbench_repo_flow drop constraint if exists workbench_repo_flow_pkey`,
  `alter table workbench_repo_flow add constraint workbench_repo_flow_pkey primary key (host_id, repo)`,
  `alter table workbench_jobs add column if not exists host_id text not null default 'github' references git_hosts(id)`,
  `alter table workbench_jobs alter column host_id drop default`,
  `alter table workbench_repo_requests add column if not exists host_id text not null default 'github' references git_hosts(id)`,
  `alter table workbench_repo_requests alter column host_id drop default`,
  `alter table app_install_requests add column if not exists host_id text not null default 'github' references git_hosts(id)`,
  `alter table app_install_requests alter column host_id drop default`,
  // A plugin's `git_host_id` (filled 'github' or null before the registry)
  // now references a real row.
  `update plugins set git_host_id = null
    where git_host_id is not null and git_host_id not in (select id from git_hosts)`,
  `alter table plugins add constraint plugins_git_host_id_fkey foreign key (git_host_id) references git_hosts(id)`,
  // ── Push subscriptions know their session and their health (2026-10-31) ──
  // `session_hash` is the hex SHA-256 of the session that filed the row (the
  // id itself is a credential and is never stored): signing out deletes this
  // browser's row and no other. `failures` counts consecutive failed
  // deliveries (2xx resets it; three refusals in a row prune the row), and
  // `last_status` / `last_error` / `last_attempt_at` record the latest
  // attempt — what a devices panel reads to say why a browser stopped
  // getting alerts. ADD COLUMN with a constant default is metadata-only on
  // PG 11+, so this does not rewrite the table.
  //
  // AT THE END: MIGRATIONS is append-only and keyed by INDEX.
  `alter table push_subscriptions
     add column if not exists session_hash text,
     add column if not exists failures int not null default 0,
     add column if not exists last_status int,
     add column if not exists last_error text,
     add column if not exists last_attempt_at timestamptz`,
  `create index if not exists push_subscriptions_session_idx
     on push_subscriptions (session_hash) where session_hash is not null`,
  // ── The notification contract (2026-10-31) ───────────────────────────────
  // Wave 2's one DDL block (docs/notifications/contract.md). NO BACKFILL, on
  // purpose: `seq` stays NULL on every row filed before it (those rows keep
  // wave 1's arrival rule), the class is derived from `kind` at read time (a
  // stored class would need a full-table UPDATE and go stale on a remap), and
  // an open pre-contract row joins a group by adoption at write time. So every
  // ADD COLUMN below is metadata-only on PG 11+ (constant or NULL defaults),
  // and the cost is five CREATE INDEX scans, each under a SHARE lock that
  // holds writers — measured at 1,000,000 rows / 200 users before this
  // landed: under a second each, the whole block under 4 s, the longest
  // writer stall under 0.9 s.
  //
  // 1 · users.notify_seq — the per-user, COMMIT-ORDERED cursor. Every alerting
  //     write bumps it in its own transaction (the row lock serializes one
  //     person's writers), so a snapshot that sees notify_seq = N sees every
  //     row with seq <= N.
  `alter table users add column if not exists notify_seq bigint not null default 0`,
  // 2 · the row, v2: its seq, the coalescing key and count, the alert level
  //     ('banner' | 'feed'; NULL = a legacy row = banner), who and what it is
  //     about, Done (archived_at), the client ack (surfaced_at), and the
  //     due/done pairs the deferred push and the missed-activity mail scan.
  `alter table notifications
     add column if not exists seq bigint,
     add column if not exists group_key text,
     add column if not exists count int not null default 1,
     add column if not exists updated_at timestamptz,
     add column if not exists alert text,
     add column if not exists actor_kind text,
     add column if not exists actor_id text,
     add column if not exists actor_label text,
     add column if not exists entity_type text,
     add column if not exists entity_id text,
     add column if not exists archived_at timestamptz,
     add column if not exists surfaced_at timestamptz,
     add column if not exists push_due_at timestamptz,
     add column if not exists pushed_at timestamptz,
     add column if not exists email_due_at timestamptz,
     add column if not exists emailed_at timestamptz,
     add column if not exists email_attempts int not null default 0`,
  // 3 · seq is unique per person — and a writer bug that reused one fails loud.
  `create unique index if not exists notifications_user_seq_idx
     on notifications (user_id, seq) where seq is not null`,
  // 4 · the coalescing target: at most one OPEN row per (person, group key).
  //     A read or archived row leaves the predicate, so the next write files
  //     a fresh row.
  `create unique index if not exists notifications_open_group_idx
     on notifications (user_id, group_key)
     where group_key is not null and read_at is null and archived_at is null`,
  // 5 · resolve_entity across recipients (an approval decided, an MCP server
  //     back up).
  `create index if not exists notifications_entity_open_idx
     on notifications (entity_type, entity_id) where entity_id is not null and read_at is null`,
  // 6, 7 · the two due-work scans.
  `create index if not exists notifications_push_due_idx
     on notifications (push_due_at) where push_due_at is not null and pushed_at is null`,
  `create index if not exists notifications_email_due_idx
     on notifications (email_due_at) where email_due_at is not null and emailed_at is null`,
  // 8 · a channel's notify level (NULL = the channel type's default: DMs all,
  //     channels mentions) and its timed mute.
  `alter table channel_members
     add column if not exists notify_level text,
     add column if not exists muted_until timestamptz`,
  // 9 · a device's name in the devices list.
  `alter table push_subscriptions add column if not exists user_agent text`,
  // ── The git-hosts move, made roll-safe (2026-11-02) ──────────────────────
  // The 2026-10-27 block above shipped contract steps WITH the code that
  // stopped reading the old shapes: it deleted `app_settings.github_config`
  // after moving it into the `github` row, dropped the 'github' default from
  // every host_id, and re-keyed workbench_repos and workbench_repo_flow. The
  // previous release serves on this schema during a roll's drain, after an
  // aborted roll (its migrations stay applied) and after Roll back
  // (docs/UPDATES.md, the overlap contract), and it reads that setting and
  // inserts workbench rows without a host. So it saw GitHub as not connected
  // and every grant, job and repo request it filed failed NOT NULL. These
  // statements put back what it reads, for one release. The contract (drop
  // the two mirrors below, delete the setting, drop the defaults) ships in
  // the release after this one.
  //
  // One thing stays broken on the previous release and is documented
  // instead: its flow edit upserts ON CONFLICT (repo), and a unique index on
  // the repo alone would refuse the same owner/name on two hosts.
  //
  // 1 · The previous release's GitHub config, copied back from the row it
  //     moved to. The sealed values are the same tokens (each one names the
  //     DEK version that sealed it, and every version is kept), and the
  //     repo-creation orgs fold back into the object they came out of. Only a
  //     configured row is copied: an empty one reads the same as no setting.
  `insert into app_settings (key, value, updated_at)
   select 'github_config',
          auth || jsonb_build_object('repoCreationOrgs', to_jsonb(repo_creation_orgs)),
          now()
     from git_hosts
    where id = 'github' and kind = 'github'
      and jsonb_typeof(auth) = 'object' and auth <> '{}'::jsonb
   on conflict (key) do nothing`,
  // 2 · A workbench row the previous release files names no host. Every repo
  //     it knew was on GitHub, so the default is the `github` row again. This
  //     release names the host on every insert, so the default changes
  //     nothing here.
  `alter table workbench_repos alter column host_id set default 'github'`,
  `alter table workbench_repo_flow alter column host_id set default 'github'`,
  `alter table workbench_jobs alter column host_id set default 'github'`,
  `alter table workbench_repo_requests alter column host_id set default 'github'`,
  // 3 · The two copies stay one value while both releases can run. A write
  //     to the `github` row (this release: connect, rotate, clear) rewrites
  //     the setting, and removing the row empties it. A write to the setting
  //     (the previous release's GitHub panel) rewrites the row, or creates it
  //     when an operator had removed it. pg_trigger_depth() stops the
  //     ping-pong: a write made by one mirror does not fire the other. Each
  //     copy is rewritten only when it differs.
  `create or replace function talaria_github_host_to_setting() returns trigger as $$
     begin
       if pg_trigger_depth() > 1 then
         return null;
       end if;
       if tg_op = 'DELETE' then
         if old.id = 'github' then
           update app_settings set value = '{}'::jsonb, updated_at = now()
            where key = 'github_config' and value <> '{}'::jsonb;
         end if;
         return null;
       end if;
       if new.id = 'github' and new.kind = 'github' and jsonb_typeof(new.auth) = 'object' then
         insert into app_settings (key, value, updated_at)
         values ('github_config',
                 new.auth || jsonb_build_object('repoCreationOrgs', to_jsonb(new.repo_creation_orgs)),
                 now())
         on conflict (key) do update set value = excluded.value, updated_at = now()
          where app_settings.value is distinct from excluded.value;
       end if;
       return null;
     end;
   $$ language plpgsql`,
  `create or replace function talaria_github_setting_to_host() returns trigger as $$
     begin
       if pg_trigger_depth() > 1 or jsonb_typeof(new.value) <> 'object' then
         return null;
       end if;
       insert into git_hosts (id, kind, name, base_url, auth, repo_creation_orgs)
       values ('github', 'github', 'GitHub', 'https://github.com',
               new.value - 'repoCreationOrgs',
               case when jsonb_typeof(new.value -> 'repoCreationOrgs') = 'array'
                    then array(select jsonb_array_elements_text(new.value -> 'repoCreationOrgs'))
                    else '{}'::text[] end)
       on conflict (id) do update
          set auth = excluded.auth, repo_creation_orgs = excluded.repo_creation_orgs, updated_at = now()
        where git_hosts.kind = 'github'
          and (git_hosts.auth, git_hosts.repo_creation_orgs)
              is distinct from (excluded.auth, excluded.repo_creation_orgs);
       return null;
     end;
   $$ language plpgsql`,
  `drop trigger if exists git_hosts_github_mirror on git_hosts`,
  `create trigger git_hosts_github_mirror
     after insert or update or delete on git_hosts
     for each row execute function talaria_github_host_to_setting()`,
  `drop trigger if exists app_settings_github_mirror on app_settings`,
  `create trigger app_settings_github_mirror
     after insert or update on app_settings
     for each row when (new.key = 'github_config')
     execute function talaria_github_setting_to_host()`,
  // ── Unpriced cloud usage (2026-11-03) ────────────────────────────────────
  // The priced view (api talaria-gateway usage.rs) reads all three.
  //
  // 1 · A published price's own cache rates. OpenRouter's catalog and its
  //     per-endpoint lists publish `input_cache_write` / `input_cache_read`
  //     beside prompt/completion; the view bills cache tokens at them and
  //     falls back to the 1.25x / 0.1x multipliers only when a rate is null.
  `alter table provider_prices
     add column if not exists price_cache_write_per_mtok numeric,
     add column if not exists price_cache_read_per_mtok numeric`,
  // 2 · An admin's pricing decision for usage no published price covers:
  //     'manual' (a rate per 1M input / output / cache-write / cache-read
  //     tokens) or 'included' (a plan or free tier — $0, labelled, never a
  //     silent zero). Keyed by the ledger's own (endpoint, model) text, '' for
  //     a row booked with no endpoint, so it prices history whose endpoint was
  //     since deleted or never recorded. No foreign key on purpose: the usage
  //     it prices outlives the endpoint row.
  `create table if not exists model_price_overrides (
     endpoint text not null,
     model text not null,
     mode text not null check (mode in ('manual', 'included')),
     price_in_per_mtok numeric,
     price_out_per_mtok numeric,
     price_cache_write_per_mtok numeric,
     price_cache_read_per_mtok numeric,
     note text,
     set_by text,
     updated_at timestamptz not null default now(),
     primary key (endpoint, model),
     check (mode = 'included' or (price_in_per_mtok is not null and price_out_per_mtok is not null))
   )`,
  // 3 · What the price oracle last concluded for one endpoint's model, and
  //     why: 'priced', 'no_match' (detail = the ids it tried) or
  //     'source_failed' (detail = the source's own error). The unpriced list
  //     reads it as each model's reason.
  `create table if not exists price_lookups (
     endpoint_id uuid not null references llm_endpoints(id) on delete cascade,
     model text not null,
     outcome text not null check (outcome in ('priced', 'no_match', 'source_failed')),
     detail text,
     source text not null,
     checked_at timestamptz not null default now(),
     primary key (endpoint_id, model)
   )`,
  // Per-thread read cursors — the thread-panel twin of channel_members'
  // last_read_seq. Reading a thread is not reading the channel: replies share
  // the channel's own seq counter (insert_channel_message draws every seq
  // from channels.msg_seq), but the channel cursor advances only on the main
  // feed the panel is opened from. This row says "this person has read this
  // thread this far": monotonic by contract (greatest, never backwards —
  // mark_channel_thread_read), and a missing row means no thread cursor, so
  // the reply counts unread the way it always did.
  `create table if not exists channel_thread_reads (
     thread_root_id uuid not null references channel_messages(id) on delete cascade,
     user_id uuid not null references users(id) on delete cascade,
     last_read_seq integer not null default 0,
     updated_at timestamptz not null default now(),
     primary key (thread_root_id, user_id)
   )`,
  // The viewer's own thread cursors, as the unread predicates read them: the
  // rail's queries negate `thread_read_covers_sql!` as a top-level `not
  // exists`, which Postgres plans as an anti-join against this person's rows.
  // Keyed (user_id, thread_root_id) with the cursor included, that side is an
  // index-only read. The PK leads with the thread, so it cannot serve it, nor
  // the users ON DELETE cascade, which otherwise scans the whole table.
  `create index if not exists channel_thread_reads_user_idx
     on channel_thread_reads (user_id, thread_root_id) include (last_read_seq)`,
  // ── Negative "prices" (2026-11-03, follow-up to #682) ───────────────────────
  // OpenRouter's catalog prices its routers (openrouter/auto, /fusion,
  // nvidia/switchyard …) at "-1" — "variable", not -$1 per token — and the
  // price oracle stored that as a model-level row. #682 let the priced view
  // read model-level rows on OpenRouter, so those rows priced calls at about
  // minus their token count in dollars and drove every USD budget negative.
  // The oracle now refuses a negative or non-finite number and the view
  // reads none; this removes the rows already stored.
  `-- deliberate: a negative rate is never a price (OpenRouter's "-1" means variable); the
   -- next price pass records those models as variable-priced instead
   delete from provider_prices
    where price_in_per_mtok < 0 or price_out_per_mtok < 0
       or price_cache_write_per_mtok < 0 or price_cache_read_per_mtok < 0`,
  // The oracle's new outcome for them: the catalog lists the model with a
  // variable price, so it stays unpriced and the panel says why.
  `alter table price_lookups drop constraint if exists price_lookups_outcome_check`,
  `alter table price_lookups add constraint price_lookups_outcome_check
     check (outcome in ('priced', 'no_match', 'source_failed', 'variable'))`,
  // A ticket's old ref, after it moved boards (POST /api/tasks/{id}/move).
  // A move re-keys the ticket on its new board's counter; the (board,
  // number) it carried stays here so `PLAT-118` pasted into a doc, a chat or
  // an agent's memory still opens it (talaria-tasks `resolve_task_id` reads
  // this when no live ticket holds the ref). The board's CURRENT prefix
  // spells the ref, as for a live ticket. Both sides cascade: a deleted board
  // retires its old refs, a deleted ticket its aliases.
  `create table if not exists task_ref_aliases (
     board_id uuid not null references boards(id) on delete cascade,
     ticket_no integer not null,
     task_id uuid not null references tasks(id) on delete cascade,
     created_at timestamptz not null default now(),
     primary key (board_id, ticket_no)
   )`,
  `create index if not exists task_ref_aliases_task_idx on task_ref_aliases (task_id)`,
  // ── How sure a catalog match is (2026-11-03, #682 review) ─────────────────
  // A catalog price records the entry it came from and how the model's id
  // reached it: 'exact', 'alias' (a stripped :tag, date or -latest) or
  // 'segment' (the last path segment). The priced view lets an admin's
  // manual rate beat a fuzzy match but not an exact one; null (a provider's
  // own price list, or a row from before this) reads as exact.
  `alter table provider_prices
     add column if not exists matched_id text,
     add column if not exists match_kind text`,
  // A match the oracle will not apply (another host's model found by its
  // last segment) is offered instead: the entry and its rates.
  `alter table price_lookups
     add column if not exists matched_id text,
     add column if not exists suggest_in_per_mtok numeric,
     add column if not exists suggest_out_per_mtok numeric,
     add column if not exists suggest_cache_write_per_mtok numeric,
     add column if not exists suggest_cache_read_per_mtok numeric`,
  `alter table price_lookups drop constraint if exists price_lookups_outcome_check`,
  `alter table price_lookups add constraint price_lookups_outcome_check
     check (outcome in ('priced', 'no_match', 'source_failed', 'variable', 'suggested'))`,
  //
  // The agent image follows Hermes' stable channel (talaria-hermes-channel,
  // docs/ARCHITECTURE.md "The fleet"). One row per image digest this instance
  // has seen on the channel: the version tag that shares the digest, the
  // image's own config schema version (read from the image, never assumed),
  // and whether it ran well here. A digest marked bad is never rolled out
  // again. Additive only: main never reads either table, so a rollback to it
  // leaves them unread.
  `create table if not exists hermes_images (
     digest text primary key,
     repository text not null,
     version text,
     config_version integer,
     status text not null default 'candidate'
       check (status in ('candidate', 'good', 'bad')),
     reason text,
     inspect jsonb not null default '{}'::jsonb,
     pulled_here boolean not null default false,
     first_seen timestamptz not null default now(),
     prepared_at timestamptz,
     good_since timestamptz,
     updated_at timestamptz not null default now()
   )`,
  // Which digest each agent's container was last told to run. An agent with
  // no row runs the channel's current image (the compiled pin until the
  // channel has moved). The rollout writes one row per agent it moves.
  `create table if not exists hermes_agent_images (
     agent_id uuid primary key references agent_defs(id) on delete cascade,
     digest text not null,
     updated_at timestamptz not null default now()
   )`,
  // When the agent was last stopped: Talaria's Stop, or a stop the agent image
  // channel found when it first ran (an agent stopped before it, by hand, or
  // by compose down). A start clears only a Stop older than its own start.
  // The channel never starts an agent that is down this way.
  `alter table agent_defs add column if not exists stopped_at timestamptz`,
  // The Hermes run id of a work session's newest turn. Dropping the stream
  // does not end a turn in the agent; a stop has to name it, and the api
  // process that read the id may be gone by the time a person presses Stop.
  `alter table runs add column if not exists agent_run_id text`,
  // WHAT ONE PERSON PINNED TO THE TOP OF THEIR COMMS RAIL: a channel (a relay
  // and a DM are channels too), an agent, or one thread with an agent, keyed
  // in the rail's own grammar (`channel:<id>`, `agent:<model>`,
  // `thread:<id>`). It lived in each browser's localStorage, so a pin made on
  // the laptop never reached the desktop app. Per person; cascade-deleted
  // with them. A key whose channel or thread is gone simply lists nothing.
  `create table if not exists comms_pins (
     user_id uuid not null references users(id) on delete cascade,
     pin_key text not null,
     created_at timestamptz not null default now(),
     primary key (user_id, pin_key)
   )`,
  // A person's timed mute of ONE AGENT's direct messages — its replies in
  // their threads and its own check-ins. The channel mute's twin
  // (channel_members.muted_until): the rows still land in-app, quiet, and no
  // toast, push or mail goes out while it holds. An expired row is the same
  // as none; unmuting deletes it.
  `create table if not exists agent_dm_mutes (
     user_id uuid not null references users(id) on delete cascade,
     agent_model text not null,
     muted_until timestamptz not null,
     primary key (user_id, agent_model)
   )`,
  // A workbench job's provisioning: Talaria clones the branch, installs the
  // toolchain and the pinned harness, and preflights it before the agent gets
  // a single command. One jsonb record (state ready / running / failed, the
  // steps, the failing step's output, a heartbeat) that the MCP answers, the
  // ticket strip and the Work view all read. NULL = never provisioned.
  `alter table workbench_jobs add column if not exists provision jsonb`,
  // WHAT A GITHUB APP ASKS FOR, AND WHAT EACH INSTALLATION ACCEPTED
  // (talaria-git-hosts' holdings, docs/WORKBENCH.md "Git hosts"). One row per
  // installation a GitHub host's App connection uses: the App's ask and the
  // installation's accepted set at the last good read (`GET /app`,
  // `GET /app/installations/{id}`), its repository selection, suspension and
  // settings page, when it was read, and why the last read failed (the last
  // good answer stays). The mint sizes tokens to `held`, the alerts read it
  // instead of GitHub, and Admin → Git hosts shows what is still waiting for
  // an org owner. Refreshed every ten minutes, after a refused mint, on a
  // host's writes and on an admin's Refresh. A new table, so roll-safe: the
  // previous release never reads it.
  `create table if not exists git_host_installations (
     host_id text not null references git_hosts(id) on delete cascade,
     installation_id bigint not null,
     account text not null default '',
     app_permissions jsonb,
     held jsonb,
     repository_selection text,
     suspended_at timestamptz,
     html_url text,
     checked_at timestamptz,
     error text,
     primary key (host_id, installation_id)
   )`,
  // THE GITHUB PERMISSIONS AN ADMIN SETS FOR AN AGENT ON A HOST
  // (talaria-git-hosts' permissions, docs/WORKBENCH.md "Git hosts"). Per
  // agent, per host: the agent's WHOLE set as `{key: level}` — any key
  // GitHub's App catalog knows, repository and organization keys alike —
  // applying to every repo the agent is granted on that host (workbench_repos
  // stays the repo gate and carries none). Written by an admin only, through
  // a compare-and-set or an approval's one-key merge; the credential door
  // mints the set, met with what the installation holds, into the agent's
  // token, and a narrowing revokes the tokens already handed out. No row is
  // the default (contents and pull requests to write, metadata to read). A
  // new table, so roll-safe: the previous release never reads it, and an
  // agent without a row carries what it always did.
  `create table if not exists agent_github_permissions (
     agent_id uuid not null references agent_defs(id) on delete cascade,
     host_id text not null references git_hosts(id) on delete cascade,
     permissions jsonb not null default '{}'::jsonb,
     updated_by uuid references users(id) on delete set null,
     updated_at timestamptz not null default now(),
     primary key (agent_id, host_id)
   )`,
  // EVERY GOOGLE CONNECTION REMEMBERS THE CLIENT THAT MINTED IT
  // (docs/GOOGLE-WORKSPACE.md "Which client a connection refreshes with").
  // OAuth binds a refresh token to the client it was issued to, so each token
  // store records that client and refreshes with it wherever it now sits
  // (talaria-google-connections' vend_grant): an operator may move a client
  // between the connections and sign-in slots without stranding a grant.
  // `reconnect_reason` is Google's words from the last time it refused that
  // client (invalid_client, unauthorized_client) — the grant is kept, never
  // cleared, and a successful refresh forgets it; `reconnect_flagged_at` is
  // when that refusal was first seen. Nullable columns, so roll-safe: the
  // previous release neither reads nor writes them. Its limit: a reconnect
  // the previous release stores (after a roll-back) keeps whatever stamp the
  // row had, and a stamped grant is only ever sent to its stamped client — so
  // if the slots were swapped meanwhile, that grant's stamp names the wrong
  // client and its next refresh is refused (cleared on invalid_grant, flagged
  // otherwise) until the person reconnects on this release.
  `alter table google_connections
     add column if not exists oauth_client_id text,
     add column if not exists reconnect_reason text,
     add column if not exists reconnect_flagged_at timestamptz`,
  `alter table google_org_connection
     add column if not exists oauth_client_id text,
     add column if not exists reconnect_reason text,
     add column if not exists reconnect_flagged_at timestamptz`,
  `alter table agent_google_connections
     add column if not exists oauth_client_id text,
     add column if not exists reconnect_reason text,
     add column if not exists reconnect_flagged_at timestamptz`,
  // The grants stored before this: every refresh so far ran on the Admin
  // UI's connections record whenever it was complete, so that record's
  // client is the one they refresh with today. An install configured in
  // ui/.env has no record to read here; its grants are stamped on their next
  // refresh, by asking Google which configured client accepts them.
  // "Complete" here is non-empty clientId and clientSecretEnc; the runtime
  // also needs the secret to open. A record sealed under a lost key (which
  // the resolver skips for the env pair) therefore stamps every grant with
  // the record's client, configured nowhere, although the env pair may be
  // what refreshed them: each answers the named reconnect instead of
  // refreshing, until the person reconnects (or an admin re-saves that
  // client, when it is the one that minted them).
  `update google_connections set oauth_client_id = s.value->>'clientId'
     from app_settings s
    where s.key = 'google_oauth_client'
      and coalesce(s.value->>'clientId', '') <> ''
      and coalesce(s.value->>'clientSecretEnc', '') <> ''
      and google_connections.oauth_client_id is null`,
  `update google_org_connection set oauth_client_id = s.value->>'clientId'
     from app_settings s
    where s.key = 'google_oauth_client'
      and coalesce(s.value->>'clientId', '') <> ''
      and coalesce(s.value->>'clientSecretEnc', '') <> ''
      and google_org_connection.oauth_client_id is null`,
  `update agent_google_connections set oauth_client_id = s.value->>'clientId'
     from app_settings s
    where s.key = 'google_oauth_client'
      and coalesce(s.value->>'clientId', '') <> ''
      and coalesce(s.value->>'clientSecretEnc', '') <> ''
      and agent_google_connections.oauth_client_id is null`,
  // AN AGENT ASKS FOR A GITHUB PERMISSION (`request_git_permission`), and an
  // admin decides it (talaria-git-hosts' requests, docs/WORKBENCH.md "Asking
  // for a permission"). One row per (agent, host, permission) while open: a
  // second raise appends to `why` and `evidence` (the partial unique index
  // below). `repo` is where the need arose; an approval merges the key into
  // the agent's set on the HOST (agent_github_permissions). `status`:
  // pending → granted (the installation holds it) or awaiting_github (an org
  // owner has not accepted it yet; a holdings refresh flips it to granted
  // when it does), denied, or withdrawn (its last grant on the host went).
  // A new table, so roll-safe: the previous release never reads it.
  `create table if not exists workbench_permission_requests (
     id uuid primary key default gen_random_uuid(),
     agent_id uuid not null references agent_defs(id) on delete cascade,
     agent_model text not null,
     host_id text not null references git_hosts(id) on delete cascade,
     repo text not null,
     permission text not null,
     level text not null,
     why text not null default '',
     evidence jsonb,
     task_id uuid references tasks(id) on delete set null,
     status text not null default 'pending',
     decided_by uuid references users(id) on delete set null,
     decision_note text,
     decided_at timestamptz,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now()
   )`,
  `create unique index if not exists workbench_permission_requests_one_open
     on workbench_permission_requests (agent_id, host_id, permission)
     where status in ('pending', 'awaiting_github')`,
  // GOOGLE'S WORKSPACE MCP SERVERS' LAST WORD ON A GRANT (docs/
  // GOOGLE-WORKSPACE.md "Google's Workspace MCP servers"). The MCP gateway
  // relays an agent's call to Google's Workspace MCP servers with the token
  // of its principal's own grant; when Google answers 401 or 403, Google's
  // words land on that grant as `last_mcp_refusal` {status, text, tool, at},
  // and the admin pack panel lists them. (A 401 that a fresh token does not
  // cure also sets the grant's `reconnect_reason`; a 403 never does.)
  // Nullable, so roll-safe: the previous release neither reads nor writes it.
  `alter table google_connections add column if not exists last_mcp_refusal jsonb`,
  `alter table google_org_connection add column if not exists last_mcp_refusal jsonb`,
  `alter table agent_google_connections add column if not exists last_mcp_refusal jsonb`,
  // AN ADMIN'S WORD ON ONE GOOGLE WORKSPACE MCP TOOL (docs/GOOGLE-WORKSPACE.md
  // "Holds"). The pack's default per tool is allow (a pinned read Google marks
  // read-only), deny (the owner's trash/spam/sensitive-label list) or hold (every
  // other tool: a person approves each call). A row here overrides that default
  // for one tool on one pack server, by name — so a tool Google adds later never
  // inherits a row — and the deny list is a floor no row lifts (the admin route
  // refuses to write one; the gateway ignores one). The row goes with its server.
  `create table if not exists mcp_tool_policies (
     server_id uuid not null references mcp_servers(id) on delete cascade,
     tool text not null,
     policy text not null check (policy in ('allow', 'hold', 'deny')),
     set_by uuid references users(id) on delete set null,
     updated_at timestamptz not null default now(),
     primary key (server_id, tool)
   )`,
  //
  // AT THE END: MIGRATIONS is append-only and keyed by INDEX.
  `alter table runs add column if not exists checkpoint_seq bigint not null default 0`,
  `create table if not exists run_checkpoints (
     run_id uuid not null references runs(id) on delete cascade,
     seq bigint not null,
     kind text not null check (kind in ('turn', 'step')),
     turn bigint,
     agent_turn_id text,
     step_no bigint,
     tool_call_id text,
     tool text,
     title text,
     status text,
     job_id uuid,
     workspace_commit text,
     workspace_tree text,
     restorable boolean not null default false,
     unrestorable_reason text,
     created_at timestamptz not null default now(),
     primary key (run_id, seq),
     unique (run_id, tool_call_id)
   )`,
  `alter table runs add column if not exists lineage_id uuid`,
  `alter table runs add column if not exists attempt_no integer not null default 1`,
  `alter table runs add column if not exists rewound_from_run_id uuid references runs(id) on delete cascade`,
  `alter table runs add column if not exists rewound_from_seq bigint`,
  `alter table runs add constraint runs_attempt_shape check (
     (lineage_id is null and rewound_from_run_id is null and rewound_from_seq is null and attempt_no = 1)
     or (lineage_id is not null and rewound_from_run_id is not null and rewound_from_seq is not null and attempt_no > 1)
   )`,
  `create unique index if not exists runs_lineage_attempt_idx
     on runs (lineage_id, attempt_no) where lineage_id is not null`,
  `alter table workbench_jobs add column if not exists run_id uuid references runs(id) on delete set null`,
  `alter table workbench_jobs add column if not exists superseded_by uuid references workbench_jobs(id) on delete set null`,
  `create index if not exists workbench_jobs_run_idx on workbench_jobs (run_id) where run_id is not null`,
  `create index if not exists run_checkpoints_job_idx on run_checkpoints (job_id) where job_id is not null`,
  // A push the pre-push gate let through, on a branch a run's job owns. The gate
  // runs before any bytes leave, so a row says the run pushed, not that the
  // remote took it, and a push made with --no-verify leaves none.
  `create table if not exists run_pushes (
     id uuid primary key default gen_random_uuid(),
     run_id uuid not null references runs(id) on delete cascade,
     job_id uuid not null references workbench_jobs(id) on delete cascade,
     branch text not null,
     created_at timestamptz not null default now()
   )`,
  `create index if not exists run_pushes_run_idx on run_pushes (run_id, created_at)`,
  `create index if not exists usage_events_ref_idx on usage_events (ref_id) where ref_id is not null`,
  // One counter per turn, bumped in the statement that takes a step's seq, so
  // two frames landing at once never share a step number.
  `alter table runs add column if not exists step_counts jsonb not null default '{}'::jsonb`,
  // A rewind in flight on a (ticket, agent) pair. The dispatcher refuses the
  // pair while the row names a live run-rewind: the ticket move a rewind makes
  // would otherwise open a fresh session before the attempt is inserted. A
  // stop block cannot carry this, because a person's move deletes a block.
  `create table if not exists work_dispatch_holds (
     task_id uuid not null references tasks(id) on delete cascade,
     agent_model text not null,
     rewind_run_id uuid not null references runs(id) on delete cascade,
     created_at timestamptz not null default now(),
     primary key (task_id, agent_model)
   )`,
  // WORDS THE AGENT WROTE AND A PERSON ONLY CHOSE. Clicking an ask option or a
  // tool chip sends the agent's own words as the person's message. The
  // conversation twin rides `messages.metadata.drafted`; a channel row had
  // nowhere to say it. An agent's review exit on a person's ask
  // (talaria-tasks `asked`) never counts such a row as the ask. Defaulted,
  // so roll-safe: the previous release neither reads nor writes it.
  `alter table channel_messages add column if not exists drafted boolean not null default false`,
  // ONE ASK, ONE EXIT. An agent takes a ticket out of review on a person's
  // message at most once per (ticket, message): the key is the claim, taken
  // before the write (update path) or under the move's row lock (board move),
  // so two calls citing one message cannot both pass. message_id names a
  // messages or channel_messages row, so it carries no foreign key. A new
  // table, so roll-safe.
  `create table if not exists task_asked_exits (
     task_id uuid not null references tasks(id) on delete cascade,
     message_id uuid not null,
     agent_model text not null,
     asked_by uuid references users(id) on delete set null,
     created_at timestamptz not null default now(),
     primary key (task_id, message_id)
   )`,
  // THE MESSAGE A CHANNEL REPLY ANSWERS. An agent's streaming reply is
  // inserted after the reply is decided (a relevance judgment in a ticket
  // room), so "the newest person's row before the reply" can be someone who
  // posted in that window, or the trigger of another reply streaming beside
  // it. The reply now carries the id of the message it was started for, and
  // an agent's review exit on a person's ask (talaria-chips `live_turn`)
  // names exactly that message's author. It names a row in the same channel,
  // which the channel's cascade already takes, so no foreign key. Nullable,
  // so roll-safe: the previous release neither reads nor writes it.
  `alter table channel_messages add column if not exists answers_message_id uuid`,
  // A BOARD SYNCS FROM A CLICKUP LIST (talaria-board-sync, docs/BOARD-SYNC.md).
  // One live connection per board: the board owns it, not the person who
  // connected it, so nothing cascades when that person goes. The credential is
  // a ClickUp personal token sealed with the secretbox (CIPHER_TARGETS lists the
  // column; Admin -> Secrets shows it). status_map is lowercased ClickUp status
  // name -> board column key; map_version and remap_pending let a mapping edit
  // made during a live run be consumed by that run's finish pass, or the next.
  // run_problems are the latest run's run-level problems (credential, list
  // gone, sweep guard), rewritten by every run. New tables, so roll-safe.
  `create table if not exists board_syncs (
     id uuid primary key default gen_random_uuid(),
     board_id uuid not null references boards(id) on delete cascade,
     provider text not null default 'clickup' check (provider in ('clickup')),
     workspace_id text,
     list_id text not null,
     list_path text,
     list_statuses jsonb not null default '[]'::jsonb,
     credential_sealed text,
     credential_hint text,
     credential_account jsonb,
     status_map jsonb not null default '{}'::jsonb,
     map_version integer not null default 0,
     remap_pending boolean not null default false,
     options jsonb not null default '{}'::jsonb,
     interval_minutes integer,
     state text not null default 'active'
       check (state in ('active', 'paused', 'needs_credential', 'disconnected')),
     watermark_ms bigint,
     last_sweep_at timestamptz,
     last_synced_at timestamptz,
     next_sync_at timestamptz,
     last_run_id uuid,
     run_problems jsonb not null default '[]'::jsonb,
     connected_by uuid references users(id) on delete set null,
     disconnected_by uuid references users(id) on delete set null,
     created_at timestamptz not null default now(),
     updated_at timestamptz not null default now(),
     disconnected_at timestamptz
   )`,
  `create unique index if not exists board_syncs_one_live on board_syncs (board_id)
     where state <> 'disconnected'`,
  `create index if not exists board_syncs_due on board_syncs (next_sync_at)
     where state = 'active'`,
  // Per-task sync state, keyed by the ClickUp task id across the instance. A row
  // exists only once a ticket was made for it, so a row whose task_id went null
  // is a ticket deleted in Talaria: the sync never makes it again. applied holds
  // the last upstream value written per field (the three-way rule's base);
  // problems is the item's current problem list, rewritten each time it syncs.
  `create table if not exists board_sync_items (
     provider text not null,
     external_id text not null,
     sync_id uuid references board_syncs(id) on delete set null,
     board_id uuid not null references boards(id) on delete cascade,
     task_id uuid unique references tasks(id) on delete set null,
     custom_id text,
     external_url text,
     remote_state text not null default 'active'
       check (remote_state in ('active', 'archived', 'deleted', 'moved', 'hidden')),
     remote_updated_ms bigint,
     applied jsonb not null default '{}'::jsonb,
     attachments jsonb not null default '{}'::jsonb,
     comments jsonb not null default '{}'::jsonb,
     problems jsonb not null default '[]'::jsonb,
     seen_run uuid,
     synced_at timestamptz,
     created_at timestamptz not null default now(),
     primary key (provider, external_id)
   )`,
  `create index if not exists board_sync_items_board_idx on board_sync_items (board_id, external_id)`,
  // The database is what makes "a re-run updates, never duplicates" true, even
  // across a crash between making a ticket and recording its item row:
  // create_task writes 'clickup:<task id>' in its own insert.
  `alter table tasks add column if not exists external_key text`,
  `create unique index if not exists tasks_external_key_idx on tasks (external_key)
     where external_key is not null`,
  // An imported comment is idempotent on its source id ('clickup:comment:<id>').
  `alter table channel_messages add column if not exists import_key text`,
  `create unique index if not exists channel_messages_import_key_idx
     on channel_messages (channel_id, import_key) where import_key is not null`,
  // One live sync per board, whoever starts it (the schedule, Sync now, a
  // re-sync of one ticket).
  `create unique index if not exists runs_one_live_board_sync on runs (subject_id)
     where kind = 'clickup-sync' and state in ('queued', 'running', 'awaiting')`,
  // A PERSON'S NOTIFICATION SETTING FOR ONE BOARD (talaria_notify::boards,
  // docs/notifications/producers.md "Each board"): a preset (all,
  // participating, mentions, off, custom), Custom's own events and scope, and
  // the cadence. No row means the person's default for every board (the
  // `boards` key of users.notify_prefs), else the built-in — Participating,
  // the audiences every ticket producer had before this table. A table, not a
  // board_members column: a team's members see its boards with no member row
  // of their own. Kept when the person leaves the board (dormant: every
  // producer re-checks access), gone with the person or the board. A new
  // table, so roll-safe: the previous release never reads it.
  `create table if not exists board_notify_prefs (
     user_id uuid not null references users(id) on delete cascade,
     board_id uuid not null references boards(id) on delete cascade,
     preset text not null,
     events text[],
     scope text,
     cadence text not null default 'instant',
     updated_at timestamptz not null default now(),
     primary key (user_id, board_id)
   )`,
  `create index if not exists board_notify_prefs_board_idx on board_notify_prefs (board_id)`,
  // WHO ADDED A WATCH (the users.id of whoever asked): a watch a person made
  // themselves is deliberate and carries its ticket's news through a board
  // they set to Off; one an editor added for them does not. NULL is a watch
  // from before this column, when the only Watch offered was a person's own,
  // so it counts as deliberate. Nullable, so roll-safe.
  `alter table task_watchers add column if not exists added_by text`,
  // A BOARD'S OWN CHANNELS for one person (talaria_notify::boards, part 2):
  // Alerts (the banner and the push, together) and Email as they choose them
  // for this board's rows, each NULL where the class matrix (Settings →
  // Notifications) decides. In-app is not a column: every row lands in the
  // inbox whatever anyone chose. Nullable, so roll-safe: the previous release
  // never reads them.
  `alter table board_notify_prefs
     add column if not exists alerts boolean,
     add column if not exists email boolean`,
  // THE OVERRIDE A ROW WAS FILED WITH (I-26): the channels a producer decided
  // for this person in place of the matrix — their setting for the board a
  // ticket row is about — each NULL where the matrix decided. Stored beside
  // the delivery columns they shaped, so the deferred push and the
  // missed-activity batcher re-check the matrix through the same override at
  // send time and never re-read a board setting. Metadata-only ADD COLUMNs
  // (NULL defaults); a rolled-back binary ignores them.
  `alter table notifications
     add column if not exists desktop_override boolean,
     add column if not exists push_override boolean,
     add column if not exists email_override boolean`,
  // DUE-DATE REMINDERS (talaria-tasks `due`, docs/notifications/producers.md
  // "Due dates"): the due date each threshold last fired for — due soon
  // (within a day) and overdue — so each fires once per due date, and moving
  // the due date re-arms both. Nullable, so roll-safe: the previous release
  // never reads them.
  `alter table tasks add column if not exists due_soon_for timestamptz`,
  `alter table tasks add column if not exists overdue_for timestamptz`,
  // The scan reads the open tickets whose due date sits in a two-day band
  // around now, every 15 minutes: by due date, over the dated, unarchived ones.
  `create index if not exists tasks_due_scan_idx on tasks (due_date)
     where due_date is not null and archived_at is null`,
  // THE DAILY BOARD DIGEST'S LEDGER (talaria-digest boards.rs): one row per
  // person, written as the pass goes. filed_on is the local date the day was
  // claimed for (so a tick inside the same send window never files it
  // twice); window_from and window_to are the stretch its rows count (the
  // next digest starts at window_to); filing_claim is the claiming pass's
  // clock (epoch ms) while it files the rows, null once every row landed —
  // nothing mails a day still filing, and a claim a dead pass left is taken
  // over once it is stale; mailed_on is the local date the mail went, or
  // there was none to send, and stays behind filed_on while a mail is owed,
  // so a failed send is retried inside the window without filing the rows
  // again. A table rather than an app_settings blob (the approvals digest
  // keeps one): each pass writes one person's row, never everyone's, and the
  // row goes with the person. New, so roll-safe: the previous release never
  // reads it.
  `create table if not exists board_digest_state (
     user_id uuid primary key references users(id) on delete cascade,
     filed_on text not null,
     window_from timestamptz not null,
     window_to timestamptz not null,
     filing_claim bigint,
     mailed_on text,
     updated_at timestamptz not null default now()
   )`,
  // WHO PAUSED A BOARD'S CLICKUP SYNC, AND WHEN (talaria-board-sync ops.rs
  // `update`, docs/BOARD-SYNC.md "Pausing"). A pause freezes the sync: no
  // scheduled run, no Sync now, no one-ticket re-sync. So the board says who
  // froze it and since when, to every member. Set when the state flips to
  // paused and cleared on resume. A credential that dies while the sync is
  // paused leaves them set, so a replaced token returns the sync to paused,
  // not active. Nullable ADD COLUMNs, so roll-safe: the previous release
  // never reads them.
  `alter table board_syncs
     add column if not exists paused_by uuid references users(id) on delete set null,
     add column if not exists paused_at timestamptz`,
  // THE DAILY BOARD DIGEST, WITHDRAWN before it reached a release (#771,
  // reverted in favour of Home's Inbox; v0.14.0, the latest release, never
  // had it). A board setting or a default for every board stored with
  // cadence 'digest' meanwhile would leave its owner hearing nothing from
  // that board: the resolver holds a digest's events and no job files them
  // any more. So each is set back to 'instant' — the preset, events, scope
  // and channels the person chose stay as they are — and the digest's ledger
  // goes. Roll-safe in both directions: the previous testing build reads
  // 'instant' like any setting, and its board digest asks who has a digest
  // cadence first and stops at nobody, so it never reaches the dropped
  // table. The digest key of notify_prefs (the approvals mail's on/off) is a
  // different key and untouched.
  `update board_notify_prefs set cadence = 'instant' where cadence = 'digest'`,
  `update users set notify_prefs = jsonb_set(notify_prefs, '{boards,cadence}', '"instant"')
     where notify_prefs -> 'boards' ->> 'cadence' = 'digest'`,
  `-- contract: the board digest's ledger goes, unread since #771 was withdrawn —
   -- no release ever shipped it (v0.14.0, the latest, predates it).
   drop table if exists board_digest_state`,
  // ── MCP catalog liveness: the probe's stamp in a table of its own (2026-11-21) ──
  // The liveness job probes 300 hosted entries every 5 minutes and stamped
  // \`live_checked_at = now()\` on each \`mcp_library_entries\` row, changed or
  // not. That column was indexed, so every stamp was a non-HOT rewrite of a
  // ~1.2 kB row on a random page of the heap plus an entry in each of the
  // table's six indexes (two GIN): about 22 kB of WAL a verdict, nearly all
  // full-page images, ~2.4 GB a day on a production instance's 215 MB
  // database — the bulk of what its slow disk had to flush. The stamp now
  // lives here: a narrow row, its primary key the only index, so a re-stamp
  // is a HOT update in place. Fillfactor 50 leaves each page room for a new
  // version of every row on it: a run's verdicts land roughly in the order
  // it asked, so one 50-verdict chunk can re-stamp a whole page (at 70, a
  // quarter of the stamps went non-HOT in the census, each one a new heap
  // page and a primary-key entry). The entry row is written only when the
  // verdict or its detail changes (talaria-mcp-library liveness.rs). No
  // foreign key: its check takes a key-share lock on the entry row, which is
  // WAL written on that very row; the run deletes orphans instead.
  `create table if not exists mcp_library_liveness (
     registry_name text primary key,
     checked_at timestamptz not null
   ) with (fillfactor = 50)`,
  // Backfilled in the rotation's own order (the run's ORDER BY), so the 300
  // rows a run stamps sit together on a handful of pages from its first run.
  // live_checked_at stays on the entry for one release, unread. A deliberate
  // exception to docs/UPDATES.md's rule that moved data keeps its old copy
  // current while both releases can run: keeping the per-probe stamp current
  // there (both writes, or a trigger) is exactly the six-index rewrite this
  // removes. The catalog sync still nulls it when an entry changes — free,
  // that upsert rewrites the row anyway — so a rolled-back release still asks
  // a changed entry first. What a previous release run on this database
  // shows: check times ("checked N ago") frozen at the upgrade until its own
  // probes re-stamp them, oldest first, about 13 hours for the whole mirror.
  // It is telemetry: verdicts, details, dead counts and the install gate
  // read live_state and live_detail, which stay current. A later release
  // drops the column.
  `insert into mcp_library_liveness (registry_name, checked_at)
     select registry_name, live_checked_at from mcp_library_entries
      where live_checked_at is not null
      order by live_checked_at, (source <> 'registry') desc, registry_name
   on conflict do nothing`,
  // Nothing reads live_checked_at any more, and the index never matched the
  // run's ORDER BY. Without it a verdict that does change inserts into five
  // indexes instead of six, and the previous release's stamps after a
  // rollback can go HOT.
  `drop index if exists mcp_library_entries_live_idx`,
  // The run's selection joins the stamps to the probe-able entries (hosted,
  // \`entry->>'url'\` an https URL). Postgres keeps no statistics on that
  // expression and guessed ~100 of 45k rows match, so it probed the stamps'
  // key once per entry (45k index lookups, 180k buffer hits) where one hash
  // join of the two tables does. The expression's own statistics give it the
  // real count; the analyze fills them now, because the mirror is rewritten
  // too rarely for autoanalyze to get round to it soon.
  `create statistics if not exists mcp_library_entries_url_stats
     on (entry->>'url') from mcp_library_entries`,
  `analyze mcp_library_entries`,
  // ── Decision models: the silences an off port wrote go (2026-12-03) ──────
  // Until this release every site that measures the decision port wrote a
  // silence row to decide_shadow on an install that never switched the port
  // on: one per research round, one per ticket message. The census then read
  // "Comparing, silent on N of N" where nothing had been asked. This release
  // writes no row while the port is off (talaria-decide's port_off); this
  // statement removes the rows already written, once, so the census of an
  // off install reads Off.
  //
  // ONLY WHILE THE STORED CHOICE IS OFF: no decide_config row, provider
  // "off", or a provider this release does not know (an unparseable row
  // reads that way too). A silence the off port wrote and one a chosen model
  // left look the same, so an install with a model chosen keeps every row:
  // there the silences are its census. A silence is a comparison (baseline
  // set) with no port answer and no provider. Answered comparisons, the
  // decisions a site acted on and derived rows all carry an answer, and are
  // untouched. Roll-safe: the previous release reads fewer rows. It wrote
  // these rows, so rolled back to, or serving beside this one during the
  // roll, it writes them again, and this statement does not run twice.
  `delete from decide_shadow
    where port_answer is null and provider = '' and baseline <> ''
      and not exists (
        select 1 from app_settings
         where key = 'decide_config'
           and value ->> 'provider' in ('jev', 'tei', 'gateway', 'custom'))`,
  // When an admin removed an endpoint's stored key (Remove key on Models,
  // Language models). Every read of the endpoint list seals the provider's
  // env key into each row that has no key (migrate_env_keys_to_cipher in
  // talaria-gateway), and that sealed a removed key straight back in. The
  // sealing skips a row with this stamp; saving a key clears it.
  `alter table llm_endpoints add column if not exists key_removed_at timestamptz`,
  // ── Decision calls reach the token ledger (2026-12-04) ──────────────────
  // Every HTTP request the decision port makes is booked in usage_events now
  // (source 'decision', agent_model `decide:<site>`, endpoint `decide:<host
  // id>` or the Language-models endpoint a pick on Your language models
  // called — talaria-decide meter.rs), so the comment on decide_shadow's
  // token columns above ("they never reach usage_events") is history: those
  // columns stay the census's per-judgment figure, and the dollars are here.
  // No LLM budget counts a decision row (talaria-gateway usage.rs,
  // spend_since). This is the request's own time, which a decision row
  // carries; NULL on every other row.
  `alter table usage_events add column if not exists latency_ms integer`,
]

// One row per APPLIED statement, keyed by its index in MIGRATIONS. The checksum
// is what makes the append-only rule enforceable rather than aspirational.
const SCHEMA_MIGRATIONS = `create table if not exists schema_migrations (
   id integer primary key,
   checksum text not null,
   applied_at timestamptz not null default now()
 )`

// Fixed advisory-lock key: two instances booting at once queue instead of
// racing. `create table if not exists` is not atomic against a concurrent
// create, and initSecretbox's select-then-insert would double-insert v1.
const MIGRATION_LOCK = 8_314_207

// Whitespace-insensitive, so reindenting a statement is not a schema change.
function checksum(stmt: string): string {
  return createHash('sha256').update(stmt.replace(/\s+/g, ' ').trim()).digest('hex')
}

// The migration run gets a POOL OF ITS OWN, and it is not an optimisation.
//
// Advisory locks are session-scoped, so the migration run needs one connection
// it can hold for the whole pass. The obvious way to get one — `sql.reserve()`
// on the application pool — is a process-killing trap, and this is the shape of
// it (postgres.js 3.4, src/index.js):
//
//   reserve() registers its pending request TWICE. It pushes `{reserve}` onto
//   the pool's shared `queries` list AND, if a connection is currently closed,
//   hands the same object to `connect()`. Only one of those two paths ever
//   settles the promise: `onopen()` resolves it by shifting it back off
//   `queries` (connection.js deliberately does NOT execute a `reserve` request
//   handed to it as `initial` — see `initial && !initial.reserve && execute`).
//   So if anything drains `queries` in between, the request is dispatched to a
//   second connection, and when both connections open they each find `queries`
//   empty and quietly return. Nothing rejects. Nothing times out. `reserve()`
//   never settles, for the life of the process.
//
//   The thing that drains `queries` is `onclose()`: `queries.length &&
//   connect(c, queries.shift())`. A connection reaching `onclose` at that
//   moment is not exotic — it is what `idle_timeout` (and `max_lifetime`, which
//   postgres.js enables BY DEFAULT at a random 30-60 minutes) does to every
//   idle pooled connection, on a timer.
//
// Which made this the M1 cold-boot wedge, deterministically rather than as a
// rare race. On an instance serving ZERO requests the ordering is fixed:
// server-entry's boot probe runs `getSql()\`select 1\`` (healthz, which
// deliberately does not migrate), leaving one connection idle with a 20s
// `idle_timeout` armed; the probe returning is also what arms every job's
// first-run timer; and the first job due — `notification-mail`, at
// firstRunDelayMs 20_000 — was therefore the process's first `db()` call, i.e.
// the first `reserve()`, landing in the same millisecond as the reap of the
// connection the probe left behind. Then `ensureMigrated()` caches that
// never-settling promise on globalThis, so EVERY later `db()` — every route,
// every other job — awaits it forever. Not a mail outage: a dead process that
// still answers static files and 200s on /api/healthz.
//
// The fix is not to move the 20s. Two timers that no longer collide are one
// dependency bump from colliding again, and `max_lifetime` would have found the
// same window hours later with no constant to blame. The fix is that the
// application pool is never `reserve()`d at all:
//
//   · `max: 1` — the pool IS the one session, so `pg_advisory_lock` and the
//     statements it guards run on the same connection without reserving.
//   · `idle_timeout: 0`, `max_lifetime: 0` — nothing reaps a connection under
//     this pool, so `onclose` never races anything. It lives for one run.
//   · ended in `finally` — the session (and with it the advisory lock) goes
//     away even if a statement throws.
//
// Cost: one extra connection, once, for as long as migrating takes.
function migrationSql(): Sql {
  return postgres(databaseUrl(), { max: 1, idle_timeout: 0, max_lifetime: 0, onnotice: () => {} })
}

async function runMigrations(): Promise<MigrationResult> {
  const sql = migrationSql()
  try {
    await sql`select pg_advisory_lock(${MIGRATION_LOCK})`
    await sql.unsafe(SCHEMA_MIGRATIONS)
    const rows = (await sql`select id, checksum from schema_migrations`) as unknown as Array<{ id: number; checksum: string }>
    const applied = new Map(rows.map((r) => [r.id, r.checksum]))
    let fresh = 0
    for (const [i, stmt] of MIGRATIONS.entries()) {
      const sum = checksum(stmt)
      const prev = applied.get(i)
      if (prev === sum) continue
      // A statement that changed under an id we already applied means the array
      // was edited in place or something was inserted mid-array — every index
      // after it now describes a different statement than the one this database
      // ran. Refuse to boot rather than apply the rest against a schema the
      // array no longer describes.
      if (prev)
        throw new Error(
          `[pg] migration ${i} changed after it was applied — MIGRATIONS is append-only: add new statements at the END of the array`,
        )
      // Its own transaction: a failure part-way leaves every earlier statement
      // applied AND recorded, so the next boot resumes here instead of replaying.
      await sql.begin(async (tx) => {
        await tx.unsafe(stmt)
        await tx`insert into schema_migrations (id, checksum) values (${i}, ${sum})`
      })
      fresh += 1
    }
    // Load/create the data key so seal()/open() are synchronous thereafter.
    await initSecretbox(sql)
    g.__talariaMigrationCount = MIGRATIONS.length
    return { applied: fresh, total: MIGRATIONS.length }
  } finally {
    // Ending the pool ends the session, which releases the advisory lock; the
    // explicit unlock is so a slow close does not hold up another instance.
    await sql`select pg_advisory_unlock(${MIGRATION_LOCK})`.catch(() => {})
    await sql.end({ timeout: 5 }).catch(() => {})
  }
}

/** What a migration pass did: how many statements it applied fresh, and the
 *  size of the array it reconciled against. `applied: 0` = already current. */
export type MigrationResult = { applied: number; total: number }

function ensureMigrated(): Promise<MigrationResult> {
  // THE COUNT IS CACHED WITH THE PROMISE, and both ride globalThis — because a
  // vite dev SSR module reload keeps globalThis while swapping the code. The
  // promise alone would then answer "migrated" for an array that GREW since
  // the process booted, and every query touching the new column would 500
  // ("column does not exist") until somebody restarted the dev server —
  // exactly the trap `preferred_effort` fell into. Growing is the only change
  // the append-only rule permits, so growth is the only thing that re-arms
  // the run: the statements already applied are no-ops against
  // schema_migrations, the appended ones apply, and an edit to an APPLIED
  // statement is still caught by the checksum check inside.
  if (g.__talariaMigrated && MIGRATIONS.length > (g.__talariaMigrationCount ?? -1)) {
    g.__talariaMigrated = undefined
  }
  if (!g.__talariaMigrated) {
    const run: Promise<MigrationResult> = runMigrations().catch((e) => {
      if (g.__talariaMigrated === run) g.__talariaMigrated = undefined
      throw e
    })
    g.__talariaMigrated = run
  }
  return g.__talariaMigrated
}

/** Migrated Postgres handle. `const sql = await db()`. */
export async function db(): Promise<Sql> {
  await ensureMigrated()
  return getSql()
}

/** Run (or join) the migration pass and report what it did. The lazy path via
 *  db() only fires on a table-backed query — and since the api cutover nothing
 *  in the boot path issues one (healthz is connectivity-only, and the api owns
 *  the tables but no DDL), so boot calls this explicitly: without it, a fresh
 *  database never migrates. See server-entry.ts's boot step for the story. */
export function migrate(): Promise<MigrationResult> {
  return ensureMigrated()
}
