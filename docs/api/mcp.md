# API reference — mcp

> **Generated** by `bun run docs:api` from the Rust router table (`api/src/routes/mod.rs`)
> and the handler modules under `api/src/routes/**` (the TS residents still serving
> `healthz` and the app dispatch excepted) — do not edit by hand.
> Change the route (or its `// doc:` note) and regenerate; `bun run check` fails on drift.
> The **Returns** column is the first success-shaped `json!({…})` literal and is heuristic —
> `…` means the shape is not a literal in source.

23 routes.

| Route | Method | Auth |
| :--- | :--- | :--- |
| [`/api/mcp`](#apimcp) | GET | `session` |
| [`/api/mcp/calls`](#apimcpcalls) | GET | `admin` |
| [`/api/mcp/calls/retention`](#apimcpcallsretention) | GET | `admin` |
| [`/api/mcp/calls/retention`](#apimcpcallsretention) | PUT | `admin` |
| [`/api/mcp/calls/summary`](#apimcpcallssummary) | GET | `admin` |
| [`/api/mcp/gw/{server}`](#apimcpgwserver) | GET | `agent` |
| [`/api/mcp/gw/{server}`](#apimcpgwserver) | POST | `agent` |
| [`/api/mcp/health`](#apimcphealth) | POST | `admin` |
| [`/api/mcp/icon`](#apimcpicon) | GET | `session` |
| [`/api/mcp/library`](#apimcplibrary) | GET | `session` + `perm:agents.manage` |
| [`/api/mcp/library/featured`](#apimcplibraryfeatured) | GET | `admin` |
| [`/api/mcp/library/featured`](#apimcplibraryfeatured) | PUT | `admin` |
| [`/api/mcp/library/liveness`](#apimcplibraryliveness) | POST | `admin` |
| [`/api/mcp/library/repo`](#apimcplibraryrepo) | POST | `admin` |
| [`/api/mcp/library/sync`](#apimcplibrarysync) | POST | `session` + `perm:agents.manage` |
| [`/api/mcp/oauth/callback`](#apimcpoauthcallback) | GET | `session` + `perm:agents.manage` |
| [`/api/mcp/oauth/start`](#apimcpoauthstart) | GET | `session` + `perm:agents.manage` |
| [`/api/mcp/servers`](#apimcpservers) | GET | `session` + `perm:agents.manage` |
| [`/api/mcp/servers`](#apimcpservers) | POST | `session` + `perm:agents.manage` |
| [`/api/mcp/servers/{id}`](#apimcpserversid) | PUT | `session` + `perm:agents.manage` |
| [`/api/mcp/servers/{id}`](#apimcpserversid) | DELETE | `session` + `perm:agents.manage` |
| [`/api/mcp/servers/{id}/oauth`](#apimcpserversidoauth) | DELETE | `admin` |
| [`/api/mcp/servers/{id}/rebuild`](#apimcpserversidrebuild) | POST | `admin` |
| [`/api/mcp/servers/{id}/rollback`](#apimcpserversidrollback) | POST | `admin` |
| [`/api/mcp/servers/{id}/update`](#apimcpserversidupdate) | POST | `admin` |
| [`/api/mcp/servers/{id}/update/check`](#apimcpserversidupdatecheck) | POST | `admin` |
| [`/api/mcp/servers/{id}/update/preview`](#apimcpserversidupdatepreview) | POST | `admin` |
| [`/api/mcp/test`](#apimcptest) | POST | `admin` |

## `/api/mcp`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp.rs)

> /api/mcp.
> GET → MCP servers per agent: the agent's own config version PLUS the org
> registry's assignments (rendered in at deploy — marked 'managed' here so
> the agent UI reflects what the /mcp view attached). Non-admins get the
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` | — | `{name, url, timeout, extras}` | 200 | — |

## `/api/mcp/calls`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_calls.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_calls.rs)

> /api/mcp/calls, /api/mcp/calls/summary and /api/mcp/calls/retention.
> The gateway's per-call record, read back for admins (`mcp_tool_calls`, one
> row per tools/call or refusal the gateway answered — see mcp::calls).
> GET /api/mcp/calls → `{calls}`, newest first: `?server=` (id or name),
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{calls}` | 200, 400 | — |

## `/api/mcp/calls/retention`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_calls.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_calls.rs)

> /api/mcp/calls, /api/mcp/calls/summary and /api/mcp/calls/retention.
> The gateway's per-call record, read back for admins (`mcp_tool_calls`, one
> row per tools/call or refusal the gateway answered — see mcp::calls).
> GET /api/mcp/calls → `{calls}`, newest first: `?server=` (id or name),
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `{days}` | 200 | — |
| PUT | `admin` | — | `{days}` | 200, 400 | — |

## `/api/mcp/calls/summary`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_calls.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_calls.rs)

> /api/mcp/calls, /api/mcp/calls/summary and /api/mcp/calls/retention.
> The gateway's per-call record, read back for admins (`mcp_tool_calls`, one
> row per tools/call or refusal the gateway answered — see mcp::calls).
> GET /api/mcp/calls → `{calls}`, newest first: `?server=` (id or name),
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `…` | 200, 400 | — |

## `/api/mcp/gw/{server}`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_gw_server.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_gw_server.rs)

> /api/mcp/gw/{server}.
> The MCP gateway — the registry's ENFORCEMENT point. Agents never see an
> upstream URL or credential: their configs point here, the agent's own
> credential identifies the caller (agent-auth), and the gateway
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `agent` | — | `…` | 200, 403, 404, 405, 502 | SSE |
| POST | `agent` | — | `…` | 200, 202, 400, 403, 404, 502 | SSE |

## `/api/mcp/health`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_health.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_health.rs)

> /api/mcp/health.
> POST → run one MCP health pass now (admin only) and answer its report:
> `{checked, changed, down, recovered, notified, servers: [{id, name, state,
> detail, event, catalogChanged}]}`. The same pass the hourly `mcp-health`
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | — | `…` | 200, 500 | — |

## `/api/mcp/icon`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_icon.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_icon.rs)

> /api/mcp/icon.
> FALLBACK marketplace icons: the publisher's favicon, proxied + cached
> server-side (warmed in bulk when library pages are served). Registry-
> declared icons hotlink directly from the client and never come through
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` | — | `…` | 200, 400, 404 | — |

## `/api/mcp/library`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_library.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_library.rs)

> /api/mcp/library.
> GET → the MCP server catalog, served from the LOCAL MIRROR of the official
> registry (`talaria_mcp_library::catalog`): `?featured=1` is the editorial
> shelf, `?q=` searches title/domain/name/description with full text, and
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` + `perm:agents.manage` | — | `…` | 200 | — |

## `/api/mcp/library/featured`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_library.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_library.rs)

> /api/mcp/library.
> GET → the MCP server catalog, served from the LOCAL MIRROR of the official
> registry (`talaria_mcp_library::catalog`): `?featured=1` is the editorial
> shelf, `?q=` searches title/domain/name/description with full text, and
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `admin` | — | `…` | 200 | — |
| PUT | `admin` | — | `…` | 200, 400 | audit |

## `/api/mcp/library/liveness`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_library.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_library.rs)

> /api/mcp/library.
> GET → the MCP server catalog, served from the LOCAL MIRROR of the official
> registry (`talaria_mcp_library::catalog`): `?featured=1` is the editorial
> shelf, `?q=` searches title/domain/name/description with full text, and
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | — | `{ok, running, catalog}` | 200 | — |

## `/api/mcp/library/repo`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_library_repo.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_library_repo.rs)

> /api/mcp/library/repo.
> POST → admin: read a repository link and answer the shelf entry that
> installs it (`talaria_mcp_source`). `url` is a repository (or a folder in
> one — `…/tree/<ref>/<folder>`), as a browser, a README or `owner/repo`
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | [body](#post-apimcplibraryrepo-body) | `{repo, entry, alternatives, installed}` | 200, 400 | audit |

### POST `/api/mcp/library/repo` body

| field | schema | notes |
| :--- | :--- | :--- |
| `url` | `string trimmed(1, 500)` |  |
| `ref` | `string?(200)` |  |

## `/api/mcp/library/sync`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_library.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_library.rs)

> /api/mcp/library.
> GET → the MCP server catalog, served from the LOCAL MIRROR of the official
> registry (`talaria_mcp_library::catalog`): `?featured=1` is the editorial
> shelf, `?q=` searches title/domain/name/description with full text, and
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `session` + `perm:agents.manage` | — | `{ok, catalog}` | 200 | — |

## `/api/mcp/oauth/callback`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_oauth_callback.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_oauth_callback.rs)

> /api/mcp/oauth/callback.
> The OAuth redirect target. The state row bound the SUBJECT when the flow
> started; this route binds the PERSON: it needs a session, and the signed-in
> user must be the subject the state names (or hold agents.manage for an
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` + `perm:agents.manage` | — | `…` | 200 | audit |

## `/api/mcp/oauth/start`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_oauth_start.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_oauth_start.rs)

> /api/mcp/oauth/start.
> GET ?server=<id>&scope=org|me → 302 into the provider's authorization page.
> scope=org (one shared connection) needs agents.manage; scope=me connects
> the signed-in user's own account on a per-user server.

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` + `perm:agents.manage` | — | `…` | 302, 400, 403, 404 | — |

## `/api/mcp/servers`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_servers.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_servers.rs)

> /api/mcp/servers.
> The org MCP registry. GET → servers + their assignments + user/team access
> (admin/agents.manage view). POST → register a server. Every mutation
> re-renders the fleet so configs pick the change up: Hermes re-reads its
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| GET | `session` + `perm:agents.manage` | — | `{servers}` | 200 | — |
| POST | `session` + `perm:agents.manage` | [body](#post-apimcpservers-body) | `{server}` | 200, 400, 403 | audit |

### POST `/api/mcp/servers` body

| field | schema | notes |
| :--- | :--- | :--- |
| `name` | `slug()` | The zod body, checked in schema order. |
| `label` | `string?(120)` |  |
| `description` | `string? nullish(500)` |  |
| `url` | `url` |  |
| `force` | `bool?` |  |
| `headers` | `optional_headers` |  |
| `env` | `optional_headers` | The package credential capture: env values + filled run-args, sealed into one blob (`pkg::SealedDoc`). |
| `timeoutSecs` | `int? nullish (>0)` |  |
| `authMode` | `enum(org|per-user)?` |  |

## `/api/mcp/servers/{id}`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_servers_id.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_servers_id.rs)

> /api/mcp/servers/{id}.
> One registry server: PUT patches config / credentials (`mergeHeaders`: set
> keys, null removes, the rest kept) / a package's sealed `env` and
> `argValues` (the same merge) and `autoUpdate` (admin) / assignment / user
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| PUT | `session` + `perm:agents.manage` | [body](#put-apimcpserversid-body) | `…` | 200, 400, 403, 404, 502 | audit |
| DELETE | `session` + `perm:agents.manage` | — | `{ok}` | 200, 400, 404 | audit |

### PUT `/api/mcp/servers/{id}` body

| field | schema | notes |
| :--- | :--- | :--- |
| `label` | `string?(120)` |  |
| `description` | `string?(500)` |  |
| `url` | `url?` |  |
| `headers` | `optional_headers` |  |
| `timeoutSecs` | `number? nullable()` |  |
| `enabled` | `bool?` |  |
| `allAgents` | `bool?` |  |
| `authMode` | `enum(org|per-user)?` |  |
| `mergeHeaders` | `merge_headers` |  |
| `refreshTools` | `bool?` |  |
| `redetectAuth` | `bool?` |  |
| `assign` | `assign` |  |
| `unassign` | `optional_string_member_max` |  |
| `userAccess` | `user_access` |  |
| `teamAccess` | `team_access` |  |
| `oauthClient` | `oauth_client` |  |
| `env` | `merge_headers` |  |
| `argValues` | `arg_fills` |  |
| `autoUpdate` | `bool?` |  |

## `/api/mcp/servers/{id}/oauth`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_servers_id_oauth.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_servers_id_oauth.rs)

> DELETE /api/mcp/servers/{id}/oauth. Disconnect the org's OAuth account
> from one MCP server — admin only. The sealed org tokens are dropped, the
> gateway answers for the server in-house again (its not-connected handshake
> and the cached catalog, every call answered with the sentence that says an
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| DELETE | `admin` | — | `{ok, disconnected}` | 200, 404, 409 | audit |

## `/api/mcp/servers/{id}/rebuild`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_servers_upkeep.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_servers_upkeep.rs)

> /api/mcp/servers/{id}/update, …/update/check, …/update/preview,
> …/rebuild, …/rollback — keeping an installed package server current
> (talaria-mcp `upkeep`).
>
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | — | `{upkeep}` | 200, 202, 400, 404, 409 | audit |

## `/api/mcp/servers/{id}/rollback`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_servers_upkeep.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_servers_upkeep.rs)

> /api/mcp/servers/{id}/update, …/update/check, …/update/preview,
> …/rebuild, …/rollback — keeping an installed package server current
> (talaria-mcp `upkeep`).
>
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | — | `{upkeep}` | 200, 202, 400, 404, 409 | audit |

## `/api/mcp/servers/{id}/update`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_servers_upkeep.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_servers_upkeep.rs)

> /api/mcp/servers/{id}/update, …/update/check, …/update/preview,
> …/rebuild, …/rollback — keeping an installed package server current
> (talaria-mcp `upkeep`).
>
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | — | `{upkeep}` | 200, 202, 400, 404, 409 | audit |

## `/api/mcp/servers/{id}/update/check`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_servers_upkeep.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_servers_upkeep.rs)

> /api/mcp/servers/{id}/update, …/update/check, …/update/preview,
> …/rebuild, …/rollback — keeping an installed package server current
> (talaria-mcp `upkeep`).
>
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | — | `{upkeep}` | 200, 400, 404 | — |

## `/api/mcp/servers/{id}/update/preview`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_servers_upkeep.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_servers_upkeep.rs)

> /api/mcp/servers/{id}/update, …/update/check, …/update/preview,
> …/rebuild, …/rollback — keeping an installed package server current
> (talaria-mcp `upkeep`).
>
> …

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | — | `…` | 200, 400, 404 | — |

## `/api/mcp/test`

Source: [`api/crates/talaria-routes-fleet/src/mcp/mcp_test.rs`](../../api/crates/talaria-routes-fleet/src/mcp/mcp_test.rs)

> /api/mcp/test.
> POST → probe an MCP server's reachability + auth state (admin only; it
> makes an outbound request to an admin-supplied URL).

| Method | Auth | Body | Returns | Status | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- |
| POST | `admin` | [body](#post-apimcptest-body) | `{state, detail}` | 200, 400 | — |

### POST `/api/mcp/test` body

| field | schema | notes |
| :--- | :--- | :--- |
| `url` | `url` |  |
| `agentSlug` | `string?(80)` |  |

