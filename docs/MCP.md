# MCP — org-wide tools for agents, governed

Talaria manages MCP (Model Context Protocol) servers **for the whole org**: register a server once,
decide which agents carry it and which tools each may use, gate which people may exercise it through
agents acting for them — and have all of it **enforced at a gateway**, not suggested by config.

## The registry (Manage → MCP)

Each server row holds identity (name, label, description), transport (url, headers, timeout), and
access rules. Four kinds of rows:

- **Registered servers** — anything you add by URL or from the marketplace.
- **The built-in Talaria toolkit** — Talaria's own tools (tickets, documents, knowledge, channels,
  research, media). Every agent carries it; you govern per-agent/per-person tool subsets, but its
  identity and lifecycle are the platform's.
- **App-published servers** (badged **app**) — a [Talaria app](./APPS.md)'s `mcp.ts` tools. Same
  governance; lifecycle follows the app; calls dispatch in-process. The catalog comes from the
  app's build: its load probe checks each tool and leaves out (and names, on the server's card)
  any that fails, so the row carries its tools the moment the app is enabled and **Discover
  tools** answers that catalog. An app that is turned off — by an admin, or by a build that broke
  — keeps its row and every agent, team and person granted it, but the row is marked **app off**
  with the reason, no agent carries it (the agents that did drop it, in place, within about a
  minute), and the gateway refuses its tools. When the app is enabled and passes its load probe
  again, the same row serves the same grants and those agents pick it back up the same way. Only
  uninstalling the app deletes the row. An admin's own
  **Disable server** is never undone by the app's lifecycle. When an update or a rebuild changes
  the catalog — a tool added, renamed or removed, a description or a schema edited — the gateway
  tells the agents granted the server to list its tools again (below), without a restart; a
  catalog that did not change tells nobody.
  A tool runs under the server's **timeout** (120 s by default) and is answered as cut off when it
  passes. App tools are never picked as an org supplier (web search and the like): the platform's
  own caller cannot reach them.
- **Per-user servers** — servers where each person connects their own account (below).
- **Google Workspace MCP servers** (badged **google · preview**, `auth_mode = 'google'`) — Google's
  own MCP servers for Gmail, Drive, Calendar, Docs, Sheets, Slides, Chat, People and Universal
  Search, in Google's Developer Preview. Off by default: an admin enables a product under
  Admin → Org → Google Workspace MCP, which creates the row `google-<product>`, assigned to no
  agent. Each call speaks as the calling agent's own Google principal (its owner's connection,
  the org account, or its own identity) through Talaria's one Google token door, never the org
  account in an owner's place. Reads run; every write, and any tool Google adds later, is
  **held**: the exact call waits in the approval queue for a person (the owner for a personal
  assistant, an admin for the org account or an agent's own identity) and runs once they approve;
  trash, spam and sensitive labels never run — nor does any call naming the TRASH or SPAM label
  in a label argument; an admin can override a tool's default, but never lift that deny list, and
  an admin's allow never reaches a personal assistant's call. The row's address, credentials
  and auth mode are the pack's, and the custom-URL form refuses Google's Workspace MCP hosts
  under every name Google serves them by (`*mcp.googleapis.com`, `*mcp.mtls.googleapis.com`,
  `*mcp.clients6.google.com`, `content-*`, and People's `/mcp` on its names); the gateway relays
  nothing to an older row that names one.
  The whole story: [GOOGLE-WORKSPACE.md](./GOOGLE-WORKSPACE.md), "Google's Workspace MCP
  servers".

## Enforcement: the gateway

Agents never see an upstream URL or credential. Their rendered configs point at
`host.docker.internal:<app port>/api/mcp/gw/<server>` — the app's own port (5273 by
default), through the gateway in the app process, not the built-in toolkit's standalone
listener on 5280. The fleet key + agent name identify the caller, and the gateway:

- resolves **effective access** = the agent's assignment ∩ (for personal assistants) the owner's
  allowance;
- **filters `tools/list`** down to the allowed set and **rejects `tools/call`** outside it; an
  agent holding a tool subset is also refused `resources/*`, `prompts/*` and `completion/*`
  (JSON-RPC `-32601`, recorded as denied), while an agent with no subset relays them as before;
- injects the right credentials upstream (org headers, org OAuth token, or the acting user's
  connected account) — a hand-edited agent config can never exceed what the registry granted;
- **binds upstream sessions to the agent they were minted for**: the `mcp-session-id` an
  upstream's `initialize` answer carries is recorded against the calling agent (Redis,
  `talaria:mcp-session:v1:<server>:<sid>`, 24 h, refreshed on use), and a later request
  presenting a session recorded for another agent is refused with JSON-RPC `-32602` ("this
  session belongs to another agent") — two agents sharing an org credential look alike to the
  upstream, so the gateway is what keeps them out of each other's sessions; a session the
  gateway never saw minted passes through, since an upstream can mint one out of band;
- tells **"no access"** from **"not connected"**. A server the agent may not use answers 403
  `no access to this MCP server`. A server it *may* use but whose account nobody connected yet
  (a per-user server whose owner has not connected, an org OAuth server nobody connected, a
  per-user server granted to an org agent) is answered in-house: `initialize` succeeds (so the
  harness keeps the server), `tools/list` answers the cached catalog filtered to the agent's
  allowance (a `connection_required` stand-in when the catalog is empty), and every call answers
  JSON-RPC `-32001` with one sentence the agent can repeat — "Your Notion account isn't connected
  to Talaria. Connect it at `<instance>/settings/connections`, then try again.", "The workspace's
  Linear connection isn't set up yet. An admin connects it on the MCP page at
  `<instance>/mcp/external`.", or "Notion is a per-user server; only a personal assistant can use
  it." The link is the verified hosting domain when set, else `AUTH_PUBLIC_URL`, else the
  request origin as the person's browser opens it (`host.docker.internal`, the agent's alias for
  a host-run app, becomes `localhost`). The in-house answers keep JSON-RPC's rules: a message
  without an `id` is a notification (202, no body), a batch answers an array, and an unknown
  protocol revision is negotiated down rather than echoed. Such servers stay in the agent's
  rendered config (an org agent carries a per-user server only when granted to it by name), the
  agent's MCP tab shows exactly what that config lists (`withheld` names a grant the config
  leaves out), and connecting moves every agent that carries the server — team grants included —
  onto the live upstream without a restart: the gateway ends the not-connected session (HTTP 404,
  which the agent's MCP client reads as "session terminated"), the agent reconnects, and the new
  session's first `tools/list` carries the list-changed notice, so the placeholder catalog is
  replaced by the real one.

Registry changes that alter what a *running* agent carries **apply in place**, without a restart,
all but one kind:

- A server granted or revoked is a name arriving in or leaving the agent's `mcp_servers`. The
  render rewrites `config.yaml` in place and a running Hermes reconciles `mcp_servers` by name about
  once a minute.
- A tool list that changes under a name the agent already holds — a tool subset widened, a team or
  user grant, an app's new catalog, an account connected — reaches it through the gateway. Every
  such change bumps the count of each server it touches (`mcp.tool_list_count:<server>`), so only
  that server is listed again, and only by the agents that hold it; per agent and server the
  gateway remembers the count it last saw, and answers the agent's next keepalive with
  `notifications/tools/list_changed` ahead of the answer, so Hermes lists the tools again. The
  keepalive is a `ping` every 180 s (Hermes's default), or a `tools/list` on a connection whose
  upstream did not answer ping, so the change lands within about three minutes. Tool subsets are
  also enforced per call, so a narrowed subset is refused at once either way.
- The exception: a server's **timeout** or **auth mode** changed under the same name rolls its
  running carriers: Hermes does not reconnect a server whose entry changed, and a session minted
  under the old credentials stays the old session. The container is recreated on the new render,
  the agent is offline for the restart, and chats wait for it. A carrier someone stopped stays
  stopped, and its next start boots on the new entry.

## Access rules

Per server:

- **Agents** — all-agents, or an explicit assignment per agent; either way each row can narrow to a
  tool subset ("All tools" is the explicit default). An agent on a team also carries that team's
  MCP grants (union with its own assignment; a team grant counts as assignment on scoped servers).
- **People** — per-person allow/deny plus optional tool subsets. For agents acting on someone's
  behalf (personal assistants), the person's allowance intersects the agent's.
- **Teams** — the same people-plane rules as a person (`mcp_team_access`). A personal assistant
  intersects its owner's allowance after team grants union in; a person's own deny still wins.

## Auth

- **Org headers** — static credentials (API keys, auth headers), SecretBox-sealed at rest as one
  JSON object (`mcp_servers.headers_sealed`; the legacy plaintext `headers` column stays `{}`),
  opened only by `talaria-mcp`'s `org_headers` module — for the gateway's upstream call,
  discovery and the platform's own tool calls. Their values never leave the api: the registry
  answers `headerKeys` (names only), the audit log records names only, and the Credentials editor
  writes a merge. A seal the instance cannot open (a database restored onto other key material)
  lists no keys, and the next Credentials save replaces it rather than failing. Rows written
  before sealing are sealed once the instance has been up past the old slot's drain
  (`TALARIA_ROLL_DRAIN_SECONDS` + 180s, because a draining old binary reads only the plaintext
  column), then again on every registry read — idempotently and safely across instances; DEK
  rotation re-seals them with the rest.
- **OAuth 2.1** — discovered from the server's 401 challenge: protected-resource metadata →
  RFC 8414 authorization-server metadata (path-aware) → dynamic client registration → PKCE.
  Providers without DCR (e.g. GitHub), or whose DCR refuses hosted callbacks (Vercel), get a
  manual OAuth-app flow: the provider's developer portal and the steps that matter there
  (`talaria-mcp-oauth/src/guides.rs`, keyed by domain), the **one canonical callback URL** (the
  verified hosting domain when set, else the request origin — computed by the api and shown
  verbatim, never by the browser), client id/secret, and an optional explicit scope list.
  Every discovered endpoint (resource metadata, authorization server, registration, authorize,
  token) is pinned to the server's own registrable domain **and must be `https://`** — a
  plain-http endpoint on the right domain is refused with a sentence naming it, the one
  exception being a loopback host the operator admitted through `TALARIA_FETCH_ALLOW_HOSTS`,
  which is how a stub on the same machine registers.
  Discovery re-runs on demand (**Re-detect auth**) and automatically when a header server starts
  answering 401 with OAuth metadata. Tokens are sealed per subject (`org` or a user), refreshed
  silently, and a revocation forces a visible reconnect. An admin disconnects the org's account
  (`DELETE /api/mcp/servers/{id}/oauth`, audited `mcp.oauth_disconnect`; card kebab →
  **Disconnect org account**): the org tokens are dropped, the gateway answers for the server
  in-house again (the cached catalog, every call answered with the not-connected sentence), and
  its carriers re-list on the list-changed notice, without a restart — the connect's path in
  reverse. A person disconnects their own
  account under Settings → Connections.
- **Per-user servers** — each person connects their own account under Settings → Connections
  (OAuth or credential form driven by the server's declared headers). An assistant carries the
  server either way; until its owner connects, every call answers with the sentence that says
  where to connect (see the gateway above).
- **Google Workspace MCP servers** — no credential of their own and no OAuth flow (the start
  route refuses them). The gateway asks Talaria's Google token door for the calling agent's
  principal (`Purpose::HostedMcp`) and injects that bearer; a legacy shared-key caller is
  refused, and a principal with no grant, or a grant minted by a client declared not marked for
  AI agents, gets the not-connected sentence for its kind (the owner's Settings → Connections,
  Admin → Org, or the agent's page) and nothing is sent to Google. Only `initialize`, `ping`,
  `tools/list`, `tools/call` and `notifications/*` are relayed (anything else is answered with
  `-32601`, or a 400 for a batch or a response), as the JSON the gate read. The gateway then
  relays the tools the pack allows (the pinned read list that Google also marks
  `readOnlyHint: true`, or an admin's override — never an allow for a personal assistant),
  **holds** every other listed tool — queued as an
  `mcp_call` approval and answered with its id, recorded as `held`, listed to the agent with the
  hold said and without Google's `outputSchema` — and refuses a denied tool, a tool Google's
  catalog does not list, any argument naming a workspace secret, and a TRASH or SPAM label in a
  label argument. Approving a held call replays it once as the queued principal, after
  re-checking the row, the policy, the labels and the agent's access to the server; an
  elicitation or a multi-round-trip request fails it, quoting Google. It says which scope a tool needs (from
  Google's per-tool protected-resource document) before asking Google, and answers Google's HTTP
  errors in Google's words — a 401 or 403 recorded on the grant as `last_mcp_refusal`, a 401
  retried once on a fresh token and, if it persists, flagged there for a reconnect (never in the
  grant's `reconnect_reason`, which is the OAuth client's) until Google accepts that grant again.
  Settings → Connections lists each enabled Google server as "via your Google connection", or asks
  for a reconnect. The health pass and **Discover
  tools** ask Google for the catalog the pack's own way: the org account's bearer when the door
  vends one, else no credential, keeping each tool's annotations and scopes.

The instance's verified **hosting domain** (Admin → Org) is the canonical base for OAuth callbacks —
see [ONBOARDING.md](./ONBOARDING.md).

## The marketplace

Manage → MCP's add flow (and an agent's MCP tab) browses a **local mirror of the official MCP
registry**. The scheduler job `mcp-library-refresh` walks the registry once
(`/v0.1/servers`, cursor-paged, latest versions only) into `mcp_library_entries`, then pulls
`updated_since` incrementals every 30 minutes; a sync can also be started from the picker
("Sync now") or `POST /api/mcp/library/sync`. Search is Postgres full text over title, publisher
domain, registry name and description, ranked brand match → title prefix → tier (official,
verified, community) → text rank, with hosted/package and tier filters. The featured shelf is the
same query over an editorial list of business publishers; publishers the registry lacks are
resolved once per day through `/.well-known/mcp.json` or a documented endpoint (GitHub) and stored
as `well-known` / `curated` rows. The live registry is consulted only while the first walk is
still running — it stalls for tens of seconds at a time, which is why the mirror exists.

**Liveness.** A good share of the registry's hosted entries no longer answer. The leased job
`mcp-library-liveness` (every 5 minutes, first run 3 minutes after boot) takes up to 300 hosted
rows — never-checked first, operator stand-ins ahead of registry rows, then the oldest check —
and POSTs one JSON-RPC `initialize` to each (6 s, `Accept: application/json, text/event-stream`,
at most 3 redirects, through the SSRF guard's resolver). The time of each check goes to
`mcp_library_liveness` (one narrow row per entry, re-stamped in place), and the verdict and its
detail go on the entry row only when they changed, 50 verdicts to a transaction committed with
`synchronous_commit = off`. The verdict, `live_state`, is:
`ok` (a 2xx JSON-RPC result or SSE data), `auth` (401/403/407 — alive, wants credentials),
`dead` (404/405/410, 5xx, DNS/connect/TLS failure, timeout, an address the guard refuses) or
`unknown` (anything else). Search sorts dead rows last and leaves them out by default, answering
`hiddenDead` so the picker can offer "N unreachable servers hidden · show" (`includeDead=1`);
every server carries `live: {state, checkedAt, detail}` (null = never checked); the featured
shelf never shows a dead row. A row the sync rewrites with a changed entry loses its check stamp
(and, if its endpoint changed, its verdict), so it is re-asked on the next run. The catalog
status carries `liveness: {checked, dead, unknown, pending}`, partitioned on the verdict:
`checked` is every row with one (a rewritten row keeps its same-URL verdict until the re-check),
`dead` and `unknown` are subsets of it, and `pending` is the hosted rows with none yet. Admins
can run a batch now with `POST /api/mcp/library/liveness`. The dead-last order, the hidden count
and the status counts are proven against a real database by the `#[ignore]`d
`talaria-mcp-library` test `catalog_live` (`DATABASE_URL=… cargo test -p talaria-mcp-library
--test catalog_live -- --ignored`).

**The operator's featured list.** The shelf is the built-in publisher list merged with the
admin's edits in `app_settings.mcp_featured` — `{domains, hidden, standIns: [{domain, title, url,
description?}]}` — edited from the marketplace's **Edit featured** link (`GET`/`PUT
/api/mcp/library/featured`, admin only, audited as `mcp.featured`). Added domains join the shelf
after the built-ins; `hidden` takes any of them (built-ins included) off it; a stand-in features
its domain by itself and wins over the registry's entry and the documented map for that
publisher (stored as a `source = 'operator'` row, `op:<domain>`). Domains must be bare hosts and
stand-in URLs https with no user name, password, query string or fragment — every member who
opens the marketplace is served the URL and the audit row keeps it, so a key belongs in the
installed server's Credentials form, not the URL. A save applies to the shelf at once: stand-in rows are written before the PUT
answers, the well-known/curated pass re-runs on the sync it triggers.

**Pointing the mirror elsewhere.** `TALARIA_MCP_REGISTRY_URL` (read once at boot) replaces the
official list endpoint — an end-to-end suite runs the mirror against a stub registry this way.
It goes through the same SSRF guard, so a loopback stub also needs `TALARIA_FETCH_ALLOW_HOSTS`.

Installing runs discovery in the same step. A server that answers 401 asks for its credentials
right there (the registry's header declarations drive the form when it has them; free header
rows otherwise), a server that speaks OAuth offers Connect, and one whose provider refuses to
self-register shows the OAuth-app setup. Every server card carries the last discovery verdict
(`probe`: ok, auth-required, unreachable, error, with the server's own words) and a
**Credentials** editor that merges keys (`mergeHeaders`: set/remove, never echo) and re-tests.

## Installing from a repository

A server the registry does not list installs from its repository link: **From a repository**
on Manage → MCP → External (admins only — it runs third-party code on this deployment), or a
link anyone can hand an admin, `/mcp?install=<repository>&ref=<branch, tag or commit>`. The
dialog is open exactly while `install` is in the URL, so the address bar is always the share
link. The link may be a repository page, its `.git` clone URL, `git@github.com:owner/repo`,
bare `owner/repo`, or a folder in a monorepo (`…/tree/<ref>/<folder>`, GitLab's
`…/-/tree/<ref>/<folder>`); a `?tab=` or `#readme` is dropped. A shared link to github.com,
gitlab.com, bitbucket.org or codeberg.org is read as soon as the dialog opens; any other host
waits for the admin's **Read repository**, so a link alone never makes the server fetch from
an address the admin has not looked at.

`POST /api/mcp/library/repo` (`talaria-mcp-source`, audited as `mcp.repo_read`) fetches the
repository at that ref through the app installer's git path (`talaria-apps`): https only, a
private repository read with the registered git host's read-only, repo-scoped login, the
credential never in argv or a URL. Git follows no redirect (`http.followRedirects=false`), and
a host that resolves to a private, loopback or link-local address is refused unless a
registered git host names it. It then asks the checkout how the server runs, and the first
answer wins:

1. **`server.json`** — the MCP registry's manifest, read by the catalog's own classifier: the
   publisher's packages or hosted endpoint, installed exactly as the marketplace entry would be.
   The repository naming its own package is the publisher's word, and is taken.
2. **A published package proven to come from the repository** — package.json's name on npm or
   pyproject's on PyPI, used only when the registry's provenance names *this* repository: npm's
   SLSA attestation (`/-/npm/v1/attestations/<name>@<version>`, the building workflow's own
   repository — never a build input the publishing client listed) or
   PyPI's Trusted Publisher record (the integrity API's `publisher.repository`). Both
   registries check the attestation when the package is published; Talaria reads their record.
   A `repository` field or project URL alone proves nothing — anyone can publish a package that
   claims a repository — so a package that only *says* it points back is not used: the
   repository is built from source instead (steps 3 and 4), and the package is offered beside
   that as an alternative with that warning, never for a repository read with credentials
   (a private repository's unpublished name is exactly what a squatter takes). With nothing to
   build, such a package is the only answer, marked unverified, and the dialog asks for an
   explicit acknowledgement. The version is the one the commit declares when the registry has
   it, else the latest, with a note; an older release can fail against today's dependencies
   (every 2025 `mcp-server-time` dies importing `mcp` 2.x), and the card quotes the server's own
   error.
3. **The repository's Dockerfile** (or Containerfile) in the linked folder. A monorepo
   Dockerfile that names its own folder (`COPY src/fs …`) builds from the repository root. A
   Dockerfile that `EXPOSE`s a port is reported (`repo.exposes`), and the install dialog offers
   HTTP on that port (path `/mcp`) beside the default stdio.
4. **A generated container** — Node: install with the lockfile's manager (`npm ci`, pnpm,
   yarn with `--frozen-lockfile`, or `--immutable` for Berry), run the `build` script when
   there is one, start package.json's `bin` (the one named like the package, else one with
   "mcp" in it) or `main`. Python: `uv tool install` the checkout and run its console script
   (PEP 621 or Poetry); a checkout with a `uv.lock` syncs exactly what it locked
   (`uv sync --frozen`) instead. A checkout with no lockfile gets a note: its dependencies
   resolve when the image is built.

Every step passed over leaves a note and the dialog shows them; a repository with nothing
runnable is refused with the list of what was looked for. The answer is a shelf entry, installed
through the ordinary `POST /api/mcp/servers` and install dialog: a name (editable — two folders
of one monorepo, or a marketplace server of the same title, would otherwise collide), env (the
declared variables, plus free-form rows for a package that declares none), run flags, and the
third-party acknowledgement. If a server already runs this repository and folder, the dialog
says so (`installed`) and links to its update instead.

Every package that came from a repository keeps its source on the row:
`package.source = {url, ref, path, sha, how}` — the link, the ref it follows (none = the
default branch), the folder, the commit installed and which step answered. That is what an
update re-reads (below).

Steps 3 and 4 install an **oci package whose image is built here**, not pulled. The row stores
the recipe as `package.build` — repository URL, the exact commit, folder, `dockerfile` /
`node` / `python`, context and entry — and the POST re-checks it, drops anything only a build
may write, and names the image from it, never from the body. The build runs behind the POST's
answer: `pull.state` reads `building`, then `ready` (and discovery runs, since the install
could not ask a server that did not exist yet) or `error` with the build's last 40 lines on the
card, secrets cut out; a failed build has **Retry the build** on its card. A generated recipe pins its base
image by digest the first time it builds (`node:22-slim@sha256:…`, the uv image likewise) and
keeps the exact Dockerfile it built (`build.dockerfileText`); the tag that was built
(`talaria-mcp-src/<repo>:<commit12>-<hash of what was built>`) is written back as the image.
So a built image the daemon has lost (pruned, a moved deployment) is rebuilt to the same tag
from the same inputs on the next spawn, on that host, without touching the row's shared
state; that call is told so. Builds run one at a time per api, on BuildKit (the image carries
the buildx plugin; the legacy builder refuses `RUN --mount`), with the repository's own build
steps and network, labelled with the instance that built them. A build or an update claims
its row with a heartbeat every 30 s; the package pass (30 s after boot, then every 5 min)
resumes one whose heartbeat has been quiet for 2 minutes — an api that stopped mid-build —
on whichever api claims it first. Pull and build answers are written field by field and only
while the row still describes what they were for, so a late answer never lands on a newer
version. The image runs as uid 65534 on a read-only root like every package, so a Dockerfile
that only works as root fails with "permission denied" in its own words.

**Trust.** A repository's Dockerfile and build scripts run on this deployment's docker daemon
with network access, as the repository's author wrote them: building is as much trust as
running the image, which is why only an admin can do it. Not built: CPU and memory caps or
egress filtering for build steps (that needs a dedicated buildx builder), a sparse fetch of a
monorepo folder (the whole repository is fetched at one commit), and Talaria verifying an
attestation's signature itself (the registry's record is read).

## Updating a server

Every package server — from a repository, the marketplace, or added by package name — can be
moved forward from its card. What it follows depends on where it came from:

| Installed from | Follows | Update available when |
|---|---|---|
| a repository, on a branch (or the default branch) | that branch | `git ls-remote` names a different commit |
| a repository, at a tag | the repository's tags | a tag newer by version order exists |
| a repository, at a commit | nothing (pinned) | never — follow a branch or tag from the update dialog |
| npm / PyPI at a version | the registry's latest | it is newer than the installed version |
| an image at a version tag | the marketplace mirror's newest version of that image | it is newer |
| an image at a moving tag (`latest`, `main`) | the tag | the registry's digest for it differs from the pinned one |

A hosted (remote) server updates itself and has nothing to update here.

**Checking.** The leased job `mcp-upkeep-check` asks every enabled package server's source every
6 hours (first run 10 minutes after boot); an admin can ask one now (Manage → **Check now**,
the card's **Check for updates**, `POST /api/mcp/servers/{id}/update/check`). The answer stays
on the row (`package.upkeep.check`: when, what is available, or the source's error). A release
newer than the last one announced files one bell notice to the admins, linking to its update
dialog; updating resolves it. The card shows **Update available** and an **Update** action.

**The update dialog** is open while `?update=<server>` is in the URL. It previews before
anything runs (`POST …/update/preview`): what runs now and what would, a link to the commits
between them (GitHub, GitLab), the resolver's notes, a warning when the repository now runs
differently (say, a Dockerfile where there was an npm package), and fields for the
environment variables the new version declares that this server has not been given (a
registry release's declarations come from the marketplace mirror's entry for that release; when
the mirror does not list it, the dialog says its settings are not known here). A newer
commit can declare an *older* release of the same package (a monorepo whose folder was not
bumped); the preview then leads with "This would install … OLDER than the … running now". For a
repository it can switch what the server follows — another branch, a tag, a commit, or `HEAD`
for the default branch — and previews that instead.

**An update is a run the api owns** (`POST …/update`, answered 202 at once; 409 while another
run holds the server). Its state is on the row, `package.upkeep.run`: `preparing` → `switching`
→ `verifying` → `done` or `failed`, with a 30 s heartbeat, so a reload, a closed tab or another
admin sees the same thing. It:

1. **Prepares beside what runs** — a repository is resolved again at the new commit and its
   image built; an image is pulled; nothing is stopped yet.
2. **Switches** the row to the new package, keeping the old one as `package.previous`, and
   gives the server any new credentials from the dialog.
3. **Verifies** — the server starts and lists its tools. Every api runs each package with a
   fingerprint of what it was started from (image or package and version, transport, run
   flags, the sealed env): a call whose row no longer matches restarts it, so an update reaches
   every api, not only the one that ran it.
4. **Rolls back on its own** when the new version does not start, and says so: "2.3.0 did not
   start: …; 2.2.2 is running again".

The run's end files a bell notice to whoever started it. An api that stops mid-run leaves the
heartbeat to go quiet; the package pass then closes a run that had not switched yet ("nothing
changed") or verifies one that had, rolling back if it does not start.

**Rebuild** rebuilds a repository image from the same commit on its base image's newest digest
(a new tag; the old image is the roll back target), or pulls an image's tag again; a pull that
brings the same digest only restarts the server. **Roll back** goes one step back, and the
version it left becomes the roll back target, so it can be undone the same way.

**Updating automatically** is a per-server switch (`PUT … {autoUpdate}`; the card's menu, the
Manage dialog). The check job then runs the update itself as `talaria`, with the same verify
and roll back. It never installs a package that no provenance ties to its repository, nor an
older release than the one running, and a release that failed automatically is not tried again
until a newer one appears.

**Settings** (`?configure=<server>`) change a package server's environment and run arguments
after install: `PUT /api/mcp/servers/{id}` with `env` (`{NAME: "value"}` sets, `{NAME: null}`
removes; merged into the sealed env, never echoed — the row carries only the names set, as
`envKeys`, to admins) and `argValues` (by declaration index, like the install). Saving restarts
the server on every api by the same fingerprint.

**Images.** The package pass removes `talaria-mcp-src/*` images this instance built that no row
needs — not the one a server runs, not its roll back target, not a run's build in flight — once
they are an hour old; deleting a server runs the same sweep. Fetch checkouts an api left behind are
removed after two hours.

## Health checks

Discovery runs when a person asks, so a revoked key or a dead host used to keep reading
"ready". The `mcp-health` job (`talaria-mcp` `health.rs`; hourly, first run two minutes after
boot, leased) re-asks every enabled **external** server — builtin, app and Workbench rows are
this deployment's own; an oci-http package is asked at its container (resolved, and started if
it stopped, the way the gateway's first call would), a stdio package not at all — and
`POST /api/mcp/health` (admin) runs the same pass on demand and answers
`{checked, changed, down, recovered, notified, servers}`. Passes in one process run one at a
time; each server's conversation gets 45 seconds whatever its own timeout, and each verdict is
written as it arrives, so one hung server delays only its own line:

- **org + headers** — `initialize` + `tools/list` with the sealed org headers. A changed tool
  *name* set replaces the cached catalog (the probe's drift line names at most twenty tools a
  side and counts the rest); assignments whose tool subset names a tool no longer
  offered land in the probe as `staleAssignments: [{agent, missing}]`, and the agent's MCP tab
  answers `assignedToolsMissing` per server (computed live against the catalog) with a one-click
  **Drop missing tools**. The tab's copy of the probe leaves `staleAssignments` out: it names
  every agent on the server, and an agent's reader may not read the others.
- **org + OAuth** — the org grant is refreshed first; a grant that was connected and that the
  provider refused to refresh is the `reconnect` probe state, and the card offers **Reconnect**.
- **per-user** — an unauthenticated handshake proves the host answers (a 401 counts), then each
  person's stored OAuth grant is refreshed; a refused one is flagged in `mcp_oauth_reconnect` and
  Settings → Connections shows **Reconnect** (`needsReconnect` on `GET /api/me/mcp`).

A server the last pass saw `ok` that this pass sees unreachable, error, auth-required or
reconnect files one in-app notification per admin (`mcp_server_down`, the capability-gaps
class) — once per transition: the pass compares against `mcp_servers.health_state` (what the
last *pass* saw), so a person's Check now cannot swallow it, and the swap is one locked update.
Recovery writes the probe only.

**Refusals are recorded where they happen.** `oauth_token_for` drops a grant whose refresh the
provider answers 400/401 and, in the same breath, flags it in `mcp_oauth_reconnect` — so a grant
the *gateway* lost mid agent call reads `reconnect` / `needsReconnect` at the next pass, not as a
first-time Connect; a fresh sign-in clears the flag. The refresh is **single-flight per grant**:
it runs under the token row's lock and re-reads the row once it holds it, so the gateway, the
health pass and a second pass refreshing one grant at once make one refresh — a provider that
rotates refresh tokens (the MCP auth spec requires it for public clients) would otherwise answer
the loser's spent token 400 and the loser would delete the winner's fresh grant. Both are proven
against Postgres by `talaria-mcp-oauth`'s ignored `refresh_live` test. While any external server's last probe is not ok, admins get one
"N MCP servers need attention" warning in `/api/alerts`. Every card says when the server was
last checked, with **Check now** (the discovery `PUT {refreshTools: true}`).

## An agent's MCP tab

Agent settings → MCP is the same registry seen from one agent: every server it carries and why
(org-wide, assigned, via a team, the Developer switch), a tool subset per assignment, the
servers it could carry with one toggle, and the marketplace / custom form for whoever may
install (`agents.manage`) — installing and assigning in one step. Assigning what already exists
is the agent's managers' call (`GET`/`POST /api/fleet/defs/{id}/mcp`). Raw endpoints are never
attached to an agent any more: the old `add` is refused, and leftover raw entries from before
the gateway are listed for removal.

## Guardrails context

The agent-facing toolkit still enforces the protocol-layer rules ([PRODUCT.md](./PRODUCT.md)):
no assign tool, no complete tool — agents report up to quality review and a human closes. MCP
governance adds the *external-tool* dimension: which outside capabilities each agent and person
gets, with the same auditability as everything else (every registry mutation is audit-logged).


## The workbench surface

`workbench` is a Talaria-owned server in this same registry, in-process like app surfaces, **not** all-agents: access is each agent's **Developer Agent** switch, and nothing else (assignment and team rows are refused for it). Its tools are the governed execution lifecycle (`doctor`, `list_repos`, `start_job`, `job_status`, `request_repo`, `request_git_permission`, `finish_job`, `prepare_env`, `pr_status`, `request_app_install`, `plugin_status`, `app_harness_fitness`) (see [`WORKBENCH.md`](./WORKBENCH.md)). The coding harness (Oh My Pi) authenticates through Talaria's gateway; the agent's grants from THIS registry are rendered into its MCP config at render time (the pass-through), so a sandboxed harness sees exactly the same governed tool world the agent does, with zero in-sandbox reconnection.
