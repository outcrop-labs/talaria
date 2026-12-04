# API reference — admin

> **Generated** by `bun run docs:api` from the Rust router table (`api/src/routes/mod.rs`)
> and the handler modules under `api/src/routes/**` (the TS residents still serving
> `healthz` and the app dispatch excepted) — do not edit by hand.
> Change the route (or its `// doc:` note) and regenerate; `bun run check` fails on drift.
> The **Returns** column is the first success-shaped `json!({…})` literal and is heuristic —
> `…` means the shape is not a literal in source.

43 routes.

| Route | Method | Auth |
| :--- | :--- | :--- |
| [`/api/admin/app-harness-models`](#apiadminapp-harness-models) | GET | `admin` |
| [`/api/admin/app-harness-models`](#apiadminapp-harness-models) | PUT | `admin` |
| [`/api/admin/apps`](#apiadminapps) | GET | `session` + `view:/apps` |
| [`/api/admin/apps`](#apiadminapps) | POST | `admin` |
| [`/api/admin/apps`](#apiadminapps) | PUT | `admin` |
| [`/api/admin/apps`](#apiadminapps) | DELETE | `admin` |
| [`/api/admin/apps/catalogs`](#apiadminappscatalogs) | GET | `session` + `view:/apps` |
| [`/api/admin/apps/catalogs`](#apiadminappscatalogs) | POST | `admin` |
| [`/api/admin/apps/catalogs`](#apiadminappscatalogs) | PUT | `admin` |
| [`/api/admin/apps/catalogs`](#apiadminappscatalogs) | DELETE | `admin` |
| [`/api/admin/apps/change-request`](#apiadminappschange-request) | POST | `session` + `view:/apps` |
| [`/api/admin/apps/install-requests`](#apiadminappsinstall-requests) | GET | `admin` |
| [`/api/admin/apps/install-requests`](#apiadminappsinstall-requests) | PUT | `admin` |
| [`/api/admin/apps/update-requests`](#apiadminappsupdate-requests) | GET | `admin` |
| [`/api/admin/apps/update-requests`](#apiadminappsupdate-requests) | PUT | `admin` |
| [`/api/admin/coding-accounts`](#apiadmincoding-accounts) | GET | `admin` |
| [`/api/admin/coding-accounts`](#apiadmincoding-accounts) | PUT | `admin` |
| [`/api/admin/decide`](#apiadmindecide) | GET | `admin` |
| [`/api/admin/decide`](#apiadmindecide) | POST | `admin` |
| [`/api/admin/decide`](#apiadmindecide) | PUT | `admin` |
| [`/api/admin/decide/hosts`](#apiadmindecidehosts) | POST | `admin` |
| [`/api/admin/decide/hosts/{id}`](#apiadmindecidehostsid) | PUT | `admin` |
| [`/api/admin/decide/hosts/{id}`](#apiadmindecidehostsid) | DELETE | `admin` |
| [`/api/admin/decide/hosts/{id}/models`](#apiadmindecidehostsidmodels) | GET | `admin` |
| [`/api/admin/decide/hosts/{id}/test`](#apiadmindecidehostsidtest) | POST | `admin` |
| [`/api/admin/decide/lenders`](#apiadmindecidelenders) | GET | `admin` |
| [`/api/admin/domains`](#apiadmindomains) | GET | `admin` |
| [`/api/admin/domains`](#apiadmindomains) | POST | `admin` |
| [`/api/admin/domains`](#apiadmindomains) | DELETE | `admin` |
| [`/api/admin/email`](#apiadminemail) | GET | `admin` |
| [`/api/admin/email`](#apiadminemail) | POST | `admin` |
| [`/api/admin/email`](#apiadminemail) | PUT | `admin` |
| [`/api/admin/encryption`](#apiadminencryption) | GET | `admin` |
| [`/api/admin/encryption`](#apiadminencryption) | POST | `admin` |
| [`/api/admin/google-client`](#apiadmingoogle-client) | GET | `admin` |
| [`/api/admin/google-client`](#apiadmingoogle-client) | PUT | `admin` |
| [`/api/admin/google-client`](#apiadmingoogle-client) | DELETE | `admin` |
| [`/api/admin/google-client/agentic`](#apiadmingoogle-clientagentic) | PUT | `admin` |
| [`/api/admin/google-client/check`](#apiadmingoogle-clientcheck) | POST | `admin` |
| [`/api/admin/google-client/login`](#apiadmingoogle-clientlogin) | PUT | `admin` |
| [`/api/admin/google/mcp`](#apiadmingooglemcp) | GET | `admin` |
| [`/api/admin/google/mcp/{product}`](#apiadmingooglemcpproduct) | POST | `admin` |
| [`/api/admin/google/mcp/{product}`](#apiadmingooglemcpproduct) | DELETE | `admin` |
| [`/api/admin/google/mcp/{product}/tools/{tool}`](#apiadmingooglemcpproducttoolstool) | PUT | `admin` |
| [`/api/admin/guardrails`](#apiadminguardrails) | GET | `admin` |
| [`/api/admin/guardrails`](#apiadminguardrails) | PUT | `admin` |
| [`/api/admin/instance`](#apiadmininstance) | GET | `admin` |
| [`/api/admin/instance`](#apiadmininstance) | POST | `admin` |
| [`/api/admin/instance`](#apiadmininstance) | PUT | `admin` |
| [`/api/admin/invites`](#apiadmininvites) | GET | `admin` |
| [`/api/admin/invites`](#apiadmininvites) | POST | `admin` |
| [`/api/admin/invites`](#apiadmininvites) | DELETE | `admin` |
| [`/api/admin/judge`](#apiadminjudge) | GET | `admin` |
| [`/api/admin/judge`](#apiadminjudge) | PUT | `admin` |
| [`/api/admin/model-fitness`](#apiadminmodel-fitness) | GET | `admin` |
| [`/api/admin/model-fitness`](#apiadminmodel-fitness) | POST | `admin` |
| [`/api/admin/model-roles`](#apiadminmodel-roles) | GET | `admin` |
| [`/api/admin/model-roles`](#apiadminmodel-roles) | PUT | `admin` |
| [`/api/admin/outreach`](#apiadminoutreach) | GET | `admin` |
| [`/api/admin/outreach`](#apiadminoutreach) | PUT | `admin` |
| [`/api/admin/password-accounts`](#apiadminpassword-accounts) | GET | `admin` |
| [`/api/admin/password-accounts`](#apiadminpassword-accounts) | POST | `admin` |
| [`/api/admin/password-accounts`](#apiadminpassword-accounts) | PUT | `admin` |
| [`/api/admin/password-accounts`](#apiadminpassword-accounts) | DELETE | `admin` |
| [`/api/admin/permissions`](#apiadminpermissions) | GET | `admin` |
| [`/api/admin/permissions`](#apiadminpermissions) | PUT | `admin` |
| [`/api/admin/platform-agents`](#apiadminplatform-agents) | GET | `admin` |
| [`/api/admin/platform-agents`](#apiadminplatform-agents) | PUT | `admin` |
| [`/api/admin/rag`](#apiadminrag) | GET | `admin` |
| [`/api/admin/rag`](#apiadminrag) | POST | `admin` |
| [`/api/admin/rag`](#apiadminrag) | PUT | `admin` |
| [`/api/admin/rag/rerank`](#apiadminragrerank) | GET | `admin` |
| [`/api/admin/search`](#apiadminsearch) | GET | `admin` |
| [`/api/admin/search`](#apiadminsearch) | PUT | `admin` |
| [`/api/admin/search/agents`](#apiadminsearchagents) | GET | `admin` |
| [`/api/admin/search/agents`](#apiadminsearchagents) | PUT | `admin` |
| [`/api/admin/secrets`](#apiadminsecrets) | GET | `admin` |
| [`/api/admin/secrets`](#apiadminsecrets) | DELETE | `admin` |
| [`/api/admin/settings`](#apiadminsettings) | GET | `admin` |
| [`/api/admin/settings`](#apiadminsettings) | PUT | `admin` |
| [`/api/admin/storage`](#apiadminstorage) | GET | `admin` |
| [`/api/admin/storage`](#apiadminstorage) | POST | `admin` |
| [`/api/admin/storage`](#apiadminstorage) | PUT | `admin` |
| [`/api/admin/updates`](#apiadminupdates) | GET | `admin` |
| [`/api/admin/updates`](#apiadminupdates) | POST | `admin` |
| [`/api/admin/updates`](#apiadminupdates) | PUT | `admin` |
| [`/api/admin/users`](#apiadminusers) | GET | `admin` |
| [`/api/admin/users`](#apiadminusers) | PUT | `admin` |
| [`/api/admin/workspace-secrets`](#apiadminworkspace-secrets) | GET | `admin` |
| [`/api/admin/workspace-secrets`](#apiadminworkspace-secrets) | POST | `admin` |

## `/api/admin/app-harness-models`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_app_harness_models.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_app_harness_models.rs)

> /api/admin/app-harness-models. The model each app harness runs on — the
> setting an admin assigns on the harness's column in Admin → Models →
> Fitness. GET → the assignments and the app harness slots that can take one.
> PUT { slot, model|null } → assign (null = back to the harness's own chain).
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{assignments, slots, slotsError}` | 200 | — |
| PUT | `admin` | [body](#put-apiadminapp-harness-models-body) | `{ok}` | 200, 400, 503 | audit |

### PUT `/api/admin/app-harness-models` body

| field | schema | notes |
| :--- | :--- | :--- |
| `model` | `nullish` |  |

## `/api/admin/apps`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_apps.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_apps.rs)

> /api/admin/apps. App administration. GET → installed apps, each with its
> triggers and their newest runs (+ ?catalog=1 for the marketplace feed,
> ?updates=1 for whether each app's source has a newer commit); an app a
> Developer Agent maintains carries `plugin` (its maintainer, owner, board
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` + `view:/apps` | — | `{apps, catalog, updates}` | 200, 403 | — |
| POST | `admin` | [body](#post-apiadminapps-body) | `{slug, sha, keptData, wipedData, grantsRemoved, build, buildError}` | 200, 400, 409 | audit |
| PUT | `admin` | [body](#put-apiadminapps-body) | `{ok}` | 200, 400, 404 | audit |
| DELETE | `admin` | [body](#delete-apiadminapps-body) | `{ok, data, grantsRemoved}` | 200, 400 | audit |

### POST `/api/admin/apps` body

| field | schema | notes |
| :--- | :--- | :--- |
| `installUrl` | `url` | installUrl: a required URL; slug: optional override, 1..64 chars. |
| `slug` | `string?(64)` |  |
| `ref` | `string?(200)` | ref: a branch, tag or commit to install (default: the default branch). |
| `secret` | `string?(200)` | secret: a workspace secret holding an https token for a host other than the GitHub connection's (its Spendable at list must name the host). |
| `keptData` | `enum(adopt|wipe)?` | keptData: data an earlier install of the slug kept — "adopt" gives it to this app, "wipe" deletes it first (default: adopt only its own). |

### PUT `/api/admin/apps` body — variant 1

| field | schema | notes |
| :--- | :--- | :--- |
| `app` | `string(1)` |  |
| `update` | `bool` |  |
| `ref` | `string?(200)` | ref: follow another branch, tag or commit from now on (default: the recorded one). |

### PUT `/api/admin/apps` body — variant 2

| field | schema | notes |
| :--- | :--- | :--- |
| `app` | `string(1)` |  |
| `updatePolicy` | `enum(…)` |  |

### PUT `/api/admin/apps` body — variant 3

| field | schema | notes |
| :--- | :--- | :--- |
| `app` | `string(1)` |  |
| `enabled` | `bool` |  |

### DELETE `/api/admin/apps` body

| field | schema | notes |
| :--- | :--- | :--- |
| `app` | `string(1)` | app: required, min 1 char; wipeData: optional boolean — true deletes the data the app stored, absent or false keeps it for a reinstall. |
| `wipeData` | `bool?` |  |

## `/api/admin/apps/catalogs`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_apps_catalogs.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_apps_catalogs.rs)

> /api/admin/apps/catalogs. The marketplace catalogs Manage → Apps →
> Discover reads — a list the operator fills (talaria-apps `catalog`).
> GET → the list, in order; POST { name, url } → add one at the end, then
> read it once and say how many apps it lists or why it could not be read;
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` + `view:/apps` | — | `{catalogs}` | 200 | — |
| POST | `admin` | [body](#post-apiadminappscatalogs-body) | `…` | 200, 400, 404, 409 | audit |
| PUT | `admin` | [body](#put-apiadminappscatalogs-body) | `{ok, catalog}` | 200, 400, 404, 409 | audit |
| DELETE | `admin` | [body](#delete-apiadminappscatalogs-body) | `{ok}` | 200, 400, 404, 409 | audit |

### POST `/api/admin/apps/catalogs` body

| field | schema | notes |
| :--- | :--- | :--- |
| `name` | `string(1, 200)` | What Discover calls this catalog, next to each app it lists. |
| `url` | `string(1, 4000)` | The index's https URL (`{"apps": [...]}`). |

### PUT `/api/admin/apps/catalogs` body — variant 1

| field | schema | notes |
| :--- | :--- | :--- |
| `order` | `uuid[](50)` |  |

### PUT `/api/admin/apps/catalogs` body — variant 2

| field | schema | notes |
| :--- | :--- | :--- |
| `id` | `uuid` |  |
| `name` | `string?(200)` |  |
| `url` | `string?(4000)` |  |
| `enabled` | `bool?` | false: Discover stops reading it, and the row stays in the list. |

### DELETE `/api/admin/apps/catalogs` body

| field | schema | notes |
| :--- | :--- | :--- |
| `id` | `uuid` |  |

## `/api/admin/apps/change-request`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_apps_change_request.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_apps_change_request.rs)

> /api/admin/apps/change-request. "Request a change" on a plugin's card in
> Manage → Apps: the request becomes a ticket for the plugin's maintaining
> agent on the plugin's board (the board of the ticket that started it),
> created and assigned by the person asking. Anyone who sees Manage → Apps
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `session` + `view:/apps` | [body](#post-apiadminappschange-request-body) | `{ok, taskId, ticketRef, boardId}` | 200, 400, 403, 404 | — |

### POST `/api/admin/apps/change-request` body

| field | schema | notes |
| :--- | :--- | :--- |
| `app` | `string(1, 64)` |  |
| `request` | `string(1)` | What should change, in the person's words: the ticket's description, its first line the title. |

## `/api/admin/apps/install-requests`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_apps_install_requests.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_apps_install_requests.rs)

> /api/admin/apps/install-requests. Agents' requests to install the app they
> built (the workbench's `request_app_install`). GET → the pending queue;
> PUT → approve (talaria-apps' credentialed install from the requested repo
> and ref, then the plugin record: the requesting agent maintains it, the
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{requests}` | 200 | — |
| PUT | `admin` | [body](#put-apiadminappsinstall-requests-body) | `{ok, status, line, slug, sha, build, buildError, warning}` | 200, 400, 404, 409 | — |

### PUT `/api/admin/apps/install-requests` body

| field | schema | notes |
| :--- | :--- | :--- |
| `id` | `uuid` |  |
| `action` | `enum(approve|reject)` |  |
| `note` | `string?(500)` | Why the admin decided; posted on the requesting ticket with the outcome. |
| `keptData` | `enum(adopt|wipe)?` | keptData: the answer to a 409 — data an earlier install of the slug kept from another repository is adopted, or wiped first. |

## `/api/admin/apps/update-requests`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_apps_update_requests.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_apps_update_requests.rs)

> /api/admin/apps/update-requests. Plugin updates waiting for an admin (the
> `app_update` approval): the maintenance pass raises one when a plugin's
> branch moves past the commit installed — a merged PR. GET → the pending
> queue; PUT → approve (talaria-apps' update: fetch, build and probe beside
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{requests}` | 200 | — |
| PUT | `admin` | [body](#put-apiadminappsupdate-requests-body) | `…` | 200, 400, 404 | — |

### PUT `/api/admin/apps/update-requests` body

| field | schema | notes |
| :--- | :--- | :--- |
| `id` | `uuid` |  |
| `action` | `enum(approve|reject)` |  |
| `note` | `string?(500)` | Why the admin decided; posted on the plugin's ticket with the outcome. |

## `/api/admin/coding-accounts`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_coding_accounts.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_coding_accounts.rs)

> /api/admin/coding-accounts. The org's policy for coding accounts: whether
> the feature exists at all, and which services it may reach.
>
> TWO CONTROLS, ON PURPOSE. Turning the feature on does not permit anything —
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{enabled, permitted, services, rosterError}` | 200 | — |
| PUT | `admin` | [body](#put-apiadmincoding-accounts-body) | `{enabled, services}` | 200, 400 | audit |

**GET** — The org's coding-account policy, with omp's full sign-in roster so an admin can see every service the harness could reach — not only the ones already allowed. A roster read failure answers an empty roster rather than a 500: the toggle and the current allowlist still render.

**PUT** — Set the feature toggle and the permitted-service allowlist. Services not on omp's roster are refused by name rather than stored as typos.

### PUT `/api/admin/coding-accounts` body

| field | schema | notes |
| :--- | :--- | :--- |
| `enabled` | `bool` |  |
| `services` | `string[](0, 100, 0, 100)` | An empty array clears the allowlist, which is a real choice: the feature on and nothing permitted yet is the state a fresh install should be in. |

## `/api/admin/decide`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_decide.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_decide.rs)

> /api/admin/decide. The decision-model port's one config row (admin).
> GET → the presets hosts are made from (in the registry's pinned order, none
> recommended), the hosts (every key redacted to `hasKey`, a borrowed one to
> its endpoint's id and name), the pick (`use`, null = Off) and its status
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{presets, wires, hosts, use, useStatus, timeoutMs, defaultTimeoutMs, catalogs, probes, shadow, sites, speechRooms}` | 200 | — |
| POST | `admin` | [body](#post-apiadmindecide-body) | `{ok, site, rows}` | 200, 400 | — |
| PUT | `admin` | [body](#put-apiadmindecide-body) | `{use, timeoutMs, useStatus}` | 200, 400 | audit |

### POST `/api/admin/decide` body

| field | schema | notes |
| :--- | :--- | :--- |
| `action` | `enum(rows)` | One action. A host is tested at /api/admin/decide/hosts/{id}/test and its models read at …/models. |
| `site` | `string(1, 80)` |  |
| `limit` | `number?(1, 200)` |  |

### PUT `/api/admin/decide` body

| field | schema | notes |
| :--- | :--- | :--- |
| `timeoutMs` | `number?(250, 60000)` |  |

## `/api/admin/decide/hosts`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_decide_hosts.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_decide_hosts.rs)

> /api/admin/decide/hosts. POST { preset, label?, url?, wire?, path?, apiKey?,
> keyFrom? } → add a decision host made from a preset, answering {host} — the
> host as GET /api/admin/decide lists it, its key redacted to `hasKey`.
> `label` defaults to the preset's and becomes the host's id as a slug (a
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | [body](#post-apiadmindecidehosts-body) | `{host}` | 200, 400 | audit |

### POST `/api/admin/decide/hosts` body

| field | schema | notes |
| :--- | :--- | :--- |
| `preset` | `enum(…)` |  |
| `label` | `string? nullable(60)` |  |
| `url` | `string? nullable(500)` |  |
| `wire` | `enum(…)` |  |
| `path` | `string? nullable(200)` |  |
| `apiKey` | `string? nullable(500)` |  |
| `keyFrom` | `uuid?` |  |

## `/api/admin/decide/hosts/{id}`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_decide_hosts_id.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_decide_hosts_id.rs)

> /api/admin/decide/hosts/{id}. PUT { label?, url?, wire?, path?, apiKey?,
> removeKey?: true, keyFrom?: uuid | null } → edit one decision host,
> answering {host}. A non-empty `apiKey` replaces the sealed key; an empty or
> absent one keeps it; `removeKey: true` clears it (and is refused beside a
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| PUT | `admin` | [body](#put-apiadmindecidehostsid-body) | `{host}` | 200, 400, 404 | audit |
| DELETE | `admin` | — | `{ok}` | 200, 400, 404, 409 | audit |

### PUT `/api/admin/decide/hosts/{id}` body

| field | schema | notes |
| :--- | :--- | :--- |
| `label` | `string? nullable(60)` |  |
| `url` | `string? nullable(500)` |  |
| `wire` | `enum(…)` |  |
| `path` | `string? nullable(200)` |  |
| `apiKey` | `string? nullable(500)` | An empty key is the masked field coming back untouched: it keeps. |
| `removeKey` | `bool?` |  |
| `keyFrom` | `uuid?` |  |

## `/api/admin/decide/hosts/{id}/models`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_decide_hosts_id_models.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_decide_hosts_id_models.rs)

> /api/admin/decide/hosts/{id}/models. GET ?refresh=1 → one host's decision
> models: {models: [{id, name?, description?, released?, route?, facts}],
> source ("live", "documented" or "endpoints"), fetchedAt, note?, caveat?,
> reader?}. Read from the host's own catalog by its preset's rule and cached
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `…` | 200, 404 | — |

## `/api/admin/decide/hosts/{id}/test`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_decide_hosts_id_test.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_decide_hosts_id_test.rs)

> /api/admin/decide/hosts/{id}/test. POST { model?, endpoint? } → ask one
> host the fixed probe questions, one per primitive its wire serves (a duplicate
> charge someone wants refunded today: does it ask for money back, which team
> takes it, how upset is the writer), answering {ok, model, latencyMs,
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | [body](#post-apiadmindecidehostsidtest-body) | `…` | 200, 400, 404 | audit |

### POST `/api/admin/decide/hosts/{id}/test` body

| field | schema | notes |
| :--- | :--- | :--- |
| `model` | `string? nullable(200)` |  |
| `endpoint` | `uuid?` |  |

## `/api/admin/decide/lenders`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_decide_lenders.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_decide_lenders.rs)

> /api/admin/decide/lenders. GET ?preset=<id>&url=<url> → {lenders: [{id,
> name}]}: the endpoints on Language models that may lend their key to a
> decision host made from that preset — by the preset's borrow rule (its
> provider slug, or an endpoint whose base URL is at the host's own origin:
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{lenders}` | 200, 400 | — |

## `/api/admin/domains`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_domains.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_domains.rs)

> /api/admin/domains. Sign-up domains. GET → the list. POST { domain } → add
> (returns the TXT token to publish). POST { verifyId } → run the DNS check.
> DELETE { id } → remove (self-joins from it stop immediately). Admins only.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{domains}` | 200 | — |
| POST | `admin` | [body](#post-apiadmindomains-body) | `{domain}` | 200, 400 | audit |
| DELETE | `admin` | [body](#delete-apiadmindomains-body) | `{ok}` | 200, 400 | audit |

### POST `/api/admin/domains` body

Body is validated imperatively (`obj.get` dispatch / element-wise walks), not
through the `crate::body` member vocabulary — the field set lives in the route
source.

### DELETE `/api/admin/domains` body

| field | schema | notes |
| :--- | :--- | :--- |
| `id` | `uuid` | just { id } — a uuid. |

## `/api/admin/email`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_email.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_email.rs)

> /api/admin/email. Transactional email config. GET → config with secrets
> MASKED (set-flags only). PUT → config patch (the write); POST { test: true }
> → send a test to the caller.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{config}` | 200 | — |
| POST | `admin` | [body](#post-apiadminemail-body) | `{ok}` | 200, 400, 502 | — |
| PUT | `admin` | [body](#put-apiadminemail-body) | `{ok}` | 200, 400 | audit |

### POST `/api/admin/email` body

Body is validated imperatively (`obj.get` dispatch / element-wise walks), not
through the `crate::body` member vocabulary — the field set lives in the route
source.

### PUT `/api/admin/email` body

| field | schema | notes |
| :--- | :--- | :--- |
| `provider` | `nullish` |  |
| `from` | `string?(200)` |  |

## `/api/admin/encryption`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_encryption.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_encryption.rs)

> /api/admin/encryption. Encryption status + one-click key rotation.
> Rotating re-generates the data key and re-encrypts every stored secret
> (provider keys, agent secrets, OAuth tokens) in a single pass — one
> action, no per-secret steps.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{keyVersion, rotatedAt, secretCount, rootSource, algorithm}` | 200 | — |
| POST | `admin` | [body](#post-apiadminencryption-body) | `{reencrypted, rootRewrapped}` | 200, 400, 500 | audit |

### POST `/api/admin/encryption` body

Body is validated imperatively (`obj.get` dispatch / element-wise walks), not
through the `crate::body` member vocabulary — the field set lives in the route
source.

## `/api/admin/google-client`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_google_client.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_google_client.rs)

> /api/admin/google-client. The Google OAuth clients, by role — the
> CONNECTIONS client every Google connection (personal, org, per-agent) runs
> on, and the optional SIGN-IN client Google login runs on (login uses the
> connections client while that slot is empty). Admins register them here
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{status, signin, loginRole, loginEnabled, loginPinnedByEnv, warnings, personalConnected, personalClientId, redirectUris, census}` | 200 | — |
| PUT | `admin` | [body](#put-apiadmingoogle-client-body) | `{status, signin, loginRole, loginEnabled, loginPinnedByEnv, warnings}` | 200, 400 | audit |
| DELETE | `admin` | — | `{status, signin, loginRole, loginEnabled, loginPinnedByEnv, warnings}` | 200, 400 | audit |

### PUT `/api/admin/google-client` body

| field | schema | notes |
| :--- | :--- | :--- |
| `clientId` | `string(1, 200)` |  |
| `clientSecret` | `string? nullish` |  |
| `hd` | `string? nullish` |  |

## `/api/admin/google-client/agentic`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_google_client.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_google_client.rs)

> /api/admin/google-client. The Google OAuth clients, by role — the
> CONNECTIONS client every Google connection (personal, org, per-agent) runs
> on, and the optional SIGN-IN client Google login runs on (login uses the
> connections client while that slot is empty). Admins register them here
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| PUT | `admin` | [body](#put-apiadmingoogle-clientagentic-body) | `{status, signin, loginRole, loginEnabled, loginPinnedByEnv, warnings}` | 200, 400, 409 | audit |

### PUT `/api/admin/google-client/agentic` body

| field | schema | notes |
| :--- | :--- | :--- |
| `clientId` | `string(1, 200)` |  |
| `agentic` | `bool? nullable` |  |

## `/api/admin/google-client/check`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_google_client.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_google_client.rs)

> /api/admin/google-client. The Google OAuth clients, by role — the
> CONNECTIONS client every Google connection (personal, org, per-agent) runs
> on, and the optional SIGN-IN client Google login runs on (login uses the
> connections client while that slot is empty). Admins register them here
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | — | `{status, signin, loginRole, loginEnabled, loginPinnedByEnv, warnings, check}` | 200, 400, 409, 502 | audit |

## `/api/admin/google-client/login`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_google_client.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_google_client.rs)

> /api/admin/google-client. The Google OAuth clients, by role — the
> CONNECTIONS client every Google connection (personal, org, per-agent) runs
> on, and the optional SIGN-IN client Google login runs on (login uses the
> connections client while that slot is empty). Admins register them here
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| PUT | `admin` | [body](#put-apiadmingoogle-clientlogin-body) | `{loginEnabled}` | 200, 400 | audit |

### PUT `/api/admin/google-client/login` body

| field | schema | notes |
| :--- | :--- | :--- |
| `enabled` | `bool` |  |

## `/api/admin/google/mcp`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_google_mcp.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_google_mcp.rs)

> /api/admin/google/mcp. The Google Workspace MCP pack (Developer Preview):
> Google's own MCP servers for Gmail, Drive, Calendar, Docs, Sheets, Slides,
> Chat, People and Universal Search, behind the MCP gateway. Off by default
> and per instance: no product reaches any agent until an admin enables it
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{previewTerms, previewTermsUrl, products, refusals}` | 200 | — |

## `/api/admin/google/mcp/{product}`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_google_mcp.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_google_mcp.rs)

> /api/admin/google/mcp. The Google Workspace MCP pack (Developer Preview):
> Google's own MCP servers for Gmail, Drive, Calendar, Docs, Sheets, Slides,
> Chat, People and Universal Search, behind the MCP gateway. Off by default
> and per instance: no product reaches any agent until an admin enables it
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | [body](#post-apiadmingooglemcpproduct-body) | `{ok, product}` | 200, 400, 404, 409 | audit |
| DELETE | `admin` | — | `{ok}` | 200, 404 | audit |

### POST `/api/admin/google/mcp/{product}` body

Body is validated imperatively (`obj.get` dispatch / element-wise walks), not
through the `crate::body` member vocabulary — the field set lives in the route
source.

## `/api/admin/google/mcp/{product}/tools/{tool}`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_google_mcp.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_google_mcp.rs)

> /api/admin/google/mcp. The Google Workspace MCP pack (Developer Preview):
> Google's own MCP servers for Gmail, Drive, Calendar, Docs, Sheets, Slides,
> Chat, People and Universal Search, behind the MCP gateway. Off by default
> and per instance: no product reaches any agent until an admin enables it
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| PUT | `admin` | — | `{ok, tool}` | 200, 400, 404 | audit |

## `/api/admin/guardrails`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_guardrails.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_guardrails.rs)

> /api/admin/guardrails. Confab guardrail config + observability (admin).
> GET → config + stats + recent findings. PUT → update config. The config
> is stored RAW (the five-key shape) and the GET reads defaults under
> stored: numbers pass through as written — never re-serialized from an f64.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{config, stats, findings, rules}` | 200 | — |
| PUT | `admin` | [body](#put-apiadminguardrails-body) | `{config}` | 200, 400 | audit |

### PUT `/api/admin/guardrails` body

| field | schema | notes |
| :--- | :--- | :--- |
| `mode` | `enum(off|observe|annotate|strict)` |  |
| `checks` | `record` |  |
| `minConfidence` | `number(0, 1)` | Validated only — the stored config passes the number through as the client wrote it (a stored 1 reads back as 1, not 1.0). |
| `policedHosts` | `array` |  |
| `coach` | `bool` |  |

## `/api/admin/instance`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_instance.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_instance.rs)

> /api/admin/instance. The instance's hosting domain and display name.
> GET → both configs. PUT { domain } sets the domain (unverified until the
> round trip passes), { domain: null } clears it; { companyName } sets the
> display name, { companyName: null } clears it — one PUT may carry either
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{instance, companyName}` | 200 | — |
| POST | `admin` | [body](#post-apiadmininstance-body) | `…` | 200, 400 | audit |
| PUT | `admin` | [body](#put-apiadmininstance-body) | `{instance, companyName}` | 200, 400 | audit |

### POST `/api/admin/instance` body

| field | schema | notes |
| :--- | :--- | :--- |
| `verify` | `literal(true)` |  |

### PUT `/api/admin/instance` body

| field | schema | notes |
| :--- | :--- | :--- |
| `companyName` | `string? nullable` |  |
| `domain` | `string? nullable(3, 253)` |  |

## `/api/admin/invites`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_invites.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_invites.rs)

> /api/admin/invites. Invites. GET → recent invites with state. POST
> { email } → create + send (re-invites re-issue with a fresh token).
> DELETE { id } → revoke.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{invites}` | 200 | — |
| POST | `admin` | [body](#post-apiadmininvites-body) | `…` | 200, 400 | audit |
| DELETE | `admin` | [body](#delete-apiadmininvites-body) | `{ok}` | 200, 400 | audit |

### POST `/api/admin/invites` body

| field | schema | notes |
| :--- | :--- | :--- |
| `email` | `string(0, 200)` | email max 200 — the empty string is legal; create_invite itself answers it. |

### DELETE `/api/admin/invites` body

| field | schema | notes |
| :--- | :--- | :--- |
| `id` | `uuid` | { id }: type message first, then "Invalid UUID". |

## `/api/admin/judge`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_judge.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_judge.rs)

> /api/admin/judge. The automated QA judge config (admin). GET → current +
> available models. PUT → enable/disable, the stance, and the judge model.
> The model is picked on Models › Roles › Judging, which writes the same
> row, so a PUT without `model` keeps it: Quality review's switch never
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{config, models}` | 200 | — |
| PUT | `admin` | [body](#put-apiadminjudge-body) | `{config}` | 200, 400 | audit |

### PUT `/api/admin/judge` body

| field | schema | notes |
| :--- | :--- | :--- |
| `enabled` | `bool` |  |
| `model` | `string? nullable(200)` | Absent = keep the stored pick (Roles › Judging's); null or blank = clear. |
| `mode` | `enum(advisory|enforcing)?` | mode defaults to 'enforcing' |

## `/api/admin/model-fitness`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_model_fitness.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_model_fitness.rs)

> /api/admin/model-fitness. Admin → Models → Fitness, over HTTP. THIS FILE
> IS PLUMBING: the admin gate, the query string, the body parse, the audit
> line, the status code. Every decision — what a capability tag says across
> a pooled endpoint set, what a run will cost, what the archive keeps and
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `…` | 200, 400 | — |
| POST | `admin` | [body](#post-apiadminmodel-fitness-body) | `{started, status, runs}` | 200, 400, 409 | audit |

### POST `/api/admin/model-fitness` body

Body is validated imperatively (`obj.get` dispatch / element-wise walks), not
through the `crate::body` member vocabulary — the field set lives in the route
source.

## `/api/admin/model-roles`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_model_roles.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_model_roles.rs)

> /api/admin/model-roles. Model Roles — which model handles each activity
> class. GET → the catalog of roles + current assignments + assignable
> models + fitness issues. PUT { role, model|null } → assign (null = back
> to auto); a `vision` assignment also re-renders the fleet. Admins only.
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{roles, assignments, models, issues, efforts}` | 200 | — |
| PUT | `admin` | [body](#put-apiadminmodel-roles-body) | `{assignments, issues, efforts}` | 200, 400 | audit |

### PUT `/api/admin/model-roles` body

| field | schema | notes |
| :--- | :--- | :--- |
| `role` | `enum(research-recon|research-brief|research-expedition|utility|code-light|code-standard|code-heavy|vision|image-generation)` | Schema order: role, then model, then effort — an invalid role outranks an invalid model, which outranks an invalid effort. |
| `model` | `string? nullable(200)` |  |
| `effort` | `string? nullable` | Absent = leave the preference alone (a model-only save); null = clear. |

## `/api/admin/outreach`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_outreach.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_outreach.rs)

> /api/admin/outreach. GET → config + per-agent proactive flags + recent
> events. PUT → save both. Admin-only; the sweep itself stays off unless
> `enabled`.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{config, agents, events}` | 200 | — |
| PUT | `admin` | [body](#put-apiadminoutreach-body) | `{ok}` | 200, 400 | audit |

### PUT `/api/admin/outreach` body

| field | schema | notes |
| :--- | :--- | :--- |
| `enabled` | `bool` |  |
| `intervalMinutes` | `number(15, 1440)` |  |
| `dailyDmCap` | `number(1, 20)` |  |
| `dailyDmTotalCap` | `number?(1, 500)` |  |
| `proactiveAgents` | `array` |  |

## `/api/admin/password-accounts`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_password_accounts.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_password_accounts.rs)

> /api/admin/password-accounts. The admin console's API for DB-backed
> password accounts (Admin → People).
>   GET    → the account list.   POST → create an account.
>   PUT    → set/reset a password. DELETE → remove the account (the person
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{accounts}` | 200 | — |
| POST | `admin` | [body](#post-apiadminpassword-accounts-body) | `{ok, userId}` | 200, 400, 409 | audit |
| PUT | `admin` | [body](#put-apiadminpassword-accounts-body) | `{ok}` | 200, 400, 404, 409 | audit |
| DELETE | `admin` | [body](#delete-apiadminpassword-accounts-body) | `{ok}` | 200, 400, 404 | audit |

### POST `/api/admin/password-accounts` body

| field | schema | notes |
| :--- | :--- | :--- |
| `email` | `email` |  |
| `password` | `string(8, 1000)` |  |
| `name` | `string?(200)` |  |

### PUT `/api/admin/password-accounts` body

| field | schema | notes |
| :--- | :--- | :--- |
| `userId` | `uuid` |  |
| `password` | `string(8, 1000)` |  |

### DELETE `/api/admin/password-accounts` body

| field | schema | notes |
| :--- | :--- | :--- |
| `userId` | `uuid` |  |

## `/api/admin/permissions`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_permissions.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_permissions.rs)

> /api/admin/permissions. Fine-grained permissions admin. GET → the catalog
> + org member defaults + every user's overrides. PUT { userId, perm,
> allowed|null } → set/clear a per-user override (null = back to the org
> default). PUT { orgDefault: { perm, enabled|null } } → tune what plain
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{catalog, orgDefaults, overrides}` | 200 | — |
| PUT | `admin` | [body](#put-apiadminpermissions-body) | `{overrides}` | 200, 400 | audit |

### PUT `/api/admin/permissions` body

Body is validated imperatively (`obj.get` dispatch / element-wise walks), not
through the `crate::body` member vocabulary — the field set lives in the route
source.

## `/api/admin/platform-agents`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_platform_agents.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_platform_agents.rs)

> /api/admin/platform-agents. Platform sub-agents — Talaria's own workers —
> and which model powers each. GET → registry + assignments + assignable
> models. PUT { id, model|null } → assign (null = back to auto). The Judge's
> pick lives in its own judge_config (shared with the Guard panel) — this
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{agents, assignments, models, efforts}` | 200 | — |
| PUT | `admin` | [body](#put-apiadminplatform-agents-body) | `{ok}` | 200, 400 | audit |

### PUT `/api/admin/platform-agents` body

| field | schema | notes |
| :--- | :--- | :--- |
| `id` | `enum(…)` |  |
| `model` | `nullish` | Tri-state: absent leaves the assignment alone, null clears it, a string sets it — the PATCH distinction nullish_member exists for. |

## `/api/admin/rag`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_rag.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_rag.rs)

> /api/admin/rag. The retrieval console. GET → services health + both repair
> runs' projections + the upgrade status + reranker providers/config +
> KB-space brain bindings. PUT → reranker config and/or a space↔brain
> binding. POST → kick a repair run (detached), or { models, key? } → a
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{health, backfill, upgrade, reindex, rerank, spaces}` | 200 | — |
| POST | `admin` | [body](#post-apiadminrag-body) | `{models}` | 200, 400 | audit |
| PUT | `admin` | [body](#put-apiadminrag-body) | `{rerank}` | 200, 400 | audit |

### POST `/api/admin/rag` body

Body is validated imperatively (`obj.get` dispatch / element-wise walks), not
through the `crate::body` member vocabulary — the field set lives in the route
source.

### PUT `/api/admin/rag` body

Body is validated imperatively (`obj.get` dispatch / element-wise walks), not
through the `crate::body` member vocabulary — the field set lives in the route
source.

## `/api/admin/rag/rerank`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_rag_rerank.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_rag_rerank.rs)

> /api/admin/rag/rerank. Models › Retrieval models. GET → the reranker's
> providers and config, plus what the embedding service serves: one probe of
> the served model (its own /info and a live dimension), never the vector
> store, so the tab loads while Qdrant is down. Writes stay on
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{rerank, embed}` | 200 | — |

## `/api/admin/search`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_search.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_search.rs)

> /api/admin/search. LIVE WEB SEARCH — where it points, and whether it is
> actually answering.
>
> WHY THE REACHABILITY CHECK IS AN ADMIN SURFACE AND NOT A LOG LINE. When
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `…` | 200 | — |
| PUT | `admin` | [body](#put-apiadminsearch-body) | `{url}` | 200, 400 | audit |

### PUT `/api/admin/search` body

| field | schema | notes |
| :--- | :--- | :--- |
| `url` | `string(0, 300)` | url max 300 — empty is a real instruction. |

## `/api/admin/search/agents`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_search_agents.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_search_agents.rs)

> /api/admin/search/agents. AGENT WEB SEARCH — the one provider every fleet
> agent's own Hermes searches with (talaria-agent-web-search). GET is the
> setting with its keys MASKED (which vendors hold one, never the value),
> the backends this build offers, and what the render hands every agent
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `…` | 200 | — |
| PUT | `admin` | [body](#put-apiadminsearchagents-body) | `…` | 200, 400 | audit |

### PUT `/api/admin/search/agents` body

| field | schema | notes |
| :--- | :--- | :--- |
| `backend` | `nullish` |  |
| `extractBackend` | `nullish` |  |
| `allowKeylessPublicTiers` | `bool?` |  |

## `/api/admin/secrets`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_secrets.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_secrets.rs)

> /api/admin/secrets. The secrets inventory. GET is a VIEW over the stores
> that own each value — presence, provenance and readability, never the
> value itself. DELETE clears one row's ciphertext, or every row that
> cannot be read.
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `…` | 200 | — |
| DELETE | `admin` | [body](#delete-apiadminsecrets-body) | `{cleared, failed}` | 200, 400, 404, 500 | audit |

### DELETE `/api/admin/secrets` body

Body is validated imperatively (`obj.get` dispatch / element-wise walks), not
through the `crate::body` member vocabulary — the field set lives in the route
source.

## `/api/admin/settings`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_settings.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_settings.rs)

> /api/admin/settings. App settings (admin). GET → current values. PUT →
> update. Grows as more app-wide settings land; audit retention was the
> first, the org-wide toolset floor the latest.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{windowHours, org, perAgent, agents}` | 200 | — |
| PUT | `admin` | [body](#put-apiadminsettings-body) | `{ok}` | 200, 400 | audit |

### PUT `/api/admin/settings` body

| field | schema | notes |
| :--- | :--- | :--- |
| `auditRetentionDays` | `number?(0, 3650)` |  |
| `cronMinIntervalMinutes` | `number?(0, 1440)` |  |
| `mandatoryDisabledToolsets` | `string[]?(1, 64, 40)` |  |

## `/api/admin/storage`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_storage.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_storage.rs)

> /api/admin/storage. Object storage (uploads blob store) config. GET →
> config (secrets masked) + blob stats + migration/sync status + the
> built-in bucket's endpoint. PUT → save config. POST → connection tests,
> local→bucket migration, or a full sync to the replica.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{config, stats, migrate, sync, internal}` | 200 | — |
| POST | `admin` | [body](#post-apiadminstorage-body) | `{sync}` | 200, 400 | audit |
| PUT | `admin` | [body](#put-apiadminstorage-body) | `{config}` | 200, 400 | audit |

### POST `/api/admin/storage` body

| field | schema | notes |
| :--- | :--- | :--- |
| `action` | `enum(test|test-replica|migrate|sync)?` |  |

### PUT `/api/admin/storage` body

| field | schema | notes |
| :--- | :--- | :--- |
| `mode` | `enum(local|internal|s3)` | Body key order: mode, the Target spread, replica — a bad mode answers before any Target field can. |
| `replica` | `record` |  |

## `/api/admin/updates`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_updates.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_updates.rs)

> /api/admin/updates — the update engine's panel surface and the fleet's
> machine surface. GET is the panel's whole read (and green's first read
> after a cutover: it runs the boot reconcile, so a run that landed while
> nobody was looking finishes the moment anyone looks). POST drives the
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{mode, sentence, migrated, running, adoption, autoUpdate, machineKeySet, available, lastCheck, lastRun, history}` | 200 | — |
| POST | `admin` | [body](#post-apiadminupdates-body) | `…` | 200, 400, 409, 500, 502, 503 | audit |
| PUT | `admin` | [body](#put-apiadminupdates-body) | `{autoUpdate}` | 200, 400, 500 | audit |

### POST `/api/admin/updates` body

| field | schema | notes |
| :--- | :--- | :--- |
| `action` | `enum(check|apply|rollback|adopt|mint-key)?` |  |
| `edgePort` | `number?(1, 65535)` |  |

### PUT `/api/admin/updates` body

| field | schema | notes |
| :--- | :--- | :--- |
| `autoUpdate` | `bool` |  |

## `/api/admin/users`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_users.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_users.rs)

> /api/admin/users. The people console. GET → every user with role, agent
> allow-list, view denials. PUT → the per-user levers, applied in order
> (role first, the assistant's elevation right behind it — a demotion
> collapses both).

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{users}` | 200 | — |
| PUT | `admin` | [body](#put-apiadminusers-body) | `{ok}` | 200, 400 | audit |

### PUT `/api/admin/users` body

| field | schema | notes |
| :--- | :--- | :--- |
| `userId` | `uuid` |  |
| `role` | `enum(admin|member)?` |  |
| `canMintKeys` | `bool?` |  |
| `assistantElevated` | `bool?` |  |

## `/api/admin/workspace-secrets`

Source: [`api/crates/talaria-routes-admin/src/admin/admin_workspace_secrets.rs`](../../api/crates/talaria-routes-admin/src/admin/admin_workspace_secrets.rs)

> /api/admin/workspace-secrets.
>
> WORKSPACE SECRETS — the credentials agents may USE without ever reading one.
>
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{secrets, folders}` | 200 | — |
| POST | `admin` | [body](#post-apiadminworkspace-secrets-body) | `{secret}` | 200, 400, 404 | audit |

### POST `/api/admin/workspace-secrets` body

| field | schema | notes |
| :--- | :--- | :--- |
| `name` | `value` | name: the alphabet check ('lowercase letters, digits, - and _') sits before the max, like the entry key. |
| `title` | `string(1, 80)` |  |
| `entries` | `array` | entries: elements parse before the array bounds run. |
| `kind` | `enum(vault|relay)?` |  |
| `note` | `string? nullish(400)` |  |
| `expiresAt` | `string? nullish(40)` |  |
| `uses` | `number? nullable(1, 1000)` | uses: int 1..1000, nullish. |
| `grantTo` | `string[]?(0, 120, 50)` |  |
| `allowedHosts` | `string[]?(0, 253, 30)` | Hosts this credential may be spent against. Empty/absent = unrestricted, which is what every secret predating the check has. |
| `name` | `string(0, 40)` |  |
| `agentModel` | `string(1, 120)` |  |
| `name` | `string(0, 40)` |  |
| `name` | `string(1, 60)` |  |
| `id` | `uuid` |  |
| `id` | `uuid` |  |
| `agentModel` | `string(1, 120)` |  |
| `on` | `bool` |  |
| `name` | `string(0, 40)` |  |
| `folderId` | `uuid? nullable` |  |

