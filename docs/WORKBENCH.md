# The Workbench

The Workbench is how Talaria's agents do **real execution work** — starting with software development — inside sandboxes scoped to their role, under lifecycle rules the platform owns. The persona (a Hermes agent) stays the judgment layer: it reads tickets, plans, communicates, and reviews. The workbench is its power tool.

The routing rule that makes the workbench the only path: **agents never do dev work in chat**. Code changes — writing, modifying, or committing code, however small — require a ticket and a workbench job. When dev work is asked for in a chat, the agent's job is to create or link the ticket, post the chat's instructions to it as comments, and move execution into a workbench; even an explicit out-of-band request routes through a ticket first.

It's a **reproducible methodology**, not a dev-only feature. Every workbench is the same six pieces; the dev workbench is simply the first instance (data, design, publishing, and web-operator workbenches ride the same chassis later):

1. **A sandbox**: the dev overlay (env, state dirs, git identity, memory ceiling) and its coding harness, composed into the agent's container by the fleet renderer.
2. **Scoped credentials** — only what the role touches (per-repo access on the repo's own git host for dev), never god tokens.
3. **A governed toolkit** — the workbench MCP: the risky lifecycle (branches, PRs, merges) is platform-owned; agents drive it with tools.
4. **Model roles**: the org's Workbench roles become the harness's own roles; the harness picks between them as it works.
5. **MCP pass-through** — the agent's existing MCP grants, rendered into each harness's native config. Nothing reconnects inside a sandbox.
6. **The audit spine** — every job transition lands in the ticket's activity next to dispatch, judge, and review events.

## The Developer Agent switch

Per agent there is exactly one control, on the agent's Summary tab:

> **Developer Agent: on / off**

On sets the agent up end to end, and nothing else needs wiring: the dev sandbox, **Oh My Pi** as its coding harness, and the Workbench tools (`doctor`, `start_job`, `finish_job`, …). Flipping it rolls the agent so the change lands. The switch is the *only* grant of the Workbench MCP server: the registry derives it from `agent_defs.developer` and ignores assignment or team rows for it, and the MCP page shows the Workbench as "every Developer Agent" with no access controls. It is also the sandbox's git door: an agent with the switch off gets no git credential and no push, whatever grants it still holds ("The credential door" below). Which repos the agent may touch stays an explicit pick, made beside its GitHub permissions in one place: the agent's **GitHub access** section, and Agent policy → GitHub access for every agent at once (see "GitHub permissions per agent").

Oh My Pi is the only harness. There is no profile registry, no per-agent harness pick, and no per-agent effort→model table. Models come from the org-wide **Workbench model roles** on /models: `code-standard` is omp's default (the `--model` on every invocation line), `code-light` its `smol` role, and `code-heavy` its `slow` and `plan` roles (rendered as `PI_SMOL_MODEL` / `PI_SLOW_MODEL` / `PI_PLAN_MODEL`). omp moves between them on its own (subagents and small steps on smol, the advisor on slow, plan mode on plan), so a job is not pinned to one model. Unset roles fall down (heavy → standard → light → utility), so a missing slot never strands a job. An agent with a **coding account** signed in runs its harness on that subscription's models instead — see [Coding accounts](#coding-accounts-the-harness-on-your-own-subscription).

## Coding accounts: the harness on your own subscription

By default a workbench harness reaches models through Talaria's gateway on the
workbench credential, metered and attributed. **Coding accounts** are the other
option: sign an agent in to a coding subscription — Claude Pro/Max, ChatGPT
Codex, GitHub Copilot, Gemini, Cursor, Z.AI, and the rest of omp's roster — and
its harness runs on that account instead.

What this does *not* change: the agent itself. The persona driving the harness
keeps the model its agent def configures, through the gateway, metered as
always. Coding accounts move the **harness's** models and nothing else.

The one consequence worth saying out loud: a harness run on a subscription does
not pass through the gateway, so **it does not land in Talaria's ledger**. The
provider's own dashboard is the record of that spend.

### Turning it on

`Admin → Agents → Coding accounts` carries two controls, and they are two on
purpose. The first enables the feature. The second is the **allowlist**: which
services this org permits. "Developers may sign agents in to coding
subscriptions" and "to anything omp supports" are different decisions, and an
org that wants Copilot and Codex but not a personal Claude Max subscription
needs to be able to say exactly that. While nothing is permitted, nobody can
sign anything in.

Removing a service stops its accounts driving any harness immediately — jobs
fall back to the gateway — but **keeps the credentials**, so re-permitting it
needs no fresh sign-in. Throwing a credential away takes someone pressing
*Sign out*.

### Signing in

On the agent's Summary tab, under the Developer Agent switch: one account per
service, per agent, signed in by the agent's own **managers** — the same people
who can change its soul or rotate its secrets. Deliberately not every holder of
`agents.manage`: that permission runs the fleet, and running the fleet is not a
licence to put a subscription behind one particular agent. Picking the same
service again replaces the account rather than adding a second one, even
through a different door — `openai-codex` and its headless device variant are
one subscription reached two ways.

The flows are **omp's own**, run by a bridge beside the api
([`omp-auth/`](../omp-auth/README.md)): nothing in Talaria encodes a provider's
client id, PKCE quirk or token endpoint. Three shapes come out of it, and the
sign-in dialog is one state machine over all three:

- **a link to open** — most authorization-code providers. They redirect to
  `http://localhost:<port>` on the machine running the flow, which is the
  instance. On a dev stack (same machine as your browser) the redirect
  completes the login by itself; on a deployed instance it lands nowhere, and
  you paste the code or the failed redirect URL back instead. That fallback is
  the provider's own, declared in omp's auth rules.
- **a link and a user code** — device-code providers. Approve it and the dialog
  finishes on its own; there is nothing to paste.
- **a question first** — some providers ask for an enterprise domain, a region
  or a login method before they hand over a link.

### Who holds the credential

**This instance does.** The whole credential, refresh token included, seals with
secretbox into Postgres and shows up in `Admin → Secrets` like every other
sealed secret. The agent's omp reads it over omp's own **auth-broker protocol**,
served at `/api/workbench/auth/v1/*` and scoped by the agent's own key — so an
agent reads exactly its own accounts and nothing else.

A snapshot hands the harness an access token with `__remote__` where the refresh
token would be, which is what makes Talaria the only thing that can refresh one:
when the token expires, omp calls back and the bridge runs the provider's own
refresher. A credential the provider declares dead is disabled with its reason,
stops being served, and says "sign in again" in the UI rather than retrying for
ever. `POST /v1/credential` — the protocol's upload — is **refused by design**:
logins are a human action in the UI, and a sandbox that could write its own
credential could grant itself a subscription.

A volume reset cannot lose these, and nothing OAuth-shaped ever reaches an
agent's config files.

### What the sandbox can see

Be plain about the other side of that: **code running in a Developer Agent's
sandbox can read the attached account's access token — or, for an API-key
account, the key itself — through the broker**, exactly as omp does. The
broker is scoped by the agent's key, and anything running as that agent (the
harness, a tool it calls, a script the job checks out and runs) holds that
key. The refresh token never leaves the api, so an OAuth access token that
leaks is a short-lived one the provider expires on its own and Talaria alone
can renew. An API key has no such clock: it is a **long-lived secret the
sandbox can exfiltrate**, and nothing here can take it back once it is out.
Attach only keys you can rotate, and rotate one the moment a job you do not
trust has run against it.

Every read of an account's credential by the sandbox writes an audit row —
`coding.snapshot_read`, actor the agent, target the account id, never a
value — rated to one row per account per ten minutes, so an operator can see
*when* the sandbox could read a credential without the long-polling harness
flooding `Admin → Audit`.

### Which plan runs a job, and on which model

A **plan** is either one of the agent's coding accounts or the Talaria gateway.
The gateway is a *choice*, not only a fallback: an agent with subscriptions
signed in can still be told to run some or all of its coding work through the
gateway, on models the org picked. Three layers decide, narrowest first:

1. **the ticket's pin** — this ticket on that plan, optionally naming one
   model;
2. **the agent's default plan** — what a job that pins nothing gets. No account
   marked default means the gateway;
3. **nothing configured** — the org's Workbench model roles, exactly as before
   this feature existed.

Role picks hang off the **plan**, not the agent, and that is the point: a plan
is a coherent set of models, so swapping plans swaps the set with it instead of
leaving `smol` on the subscription that just ran out. Within a plan, a role it
does not fill inherits its `default`; a plan that names nothing leaves the org's
roles standing.

**The per-ticket pin** is on the ticket, above the workbench jobs, because a
subscription runs out mid-ticket and the fix has to be local: move *this* ticket
onto the other account — and name the model too, since the other plan's flagship
is not always what the first plan's default role would have chosen — without
re-pointing the agent and every other ticket with it.

`start_job` resolves the plan per job and puts it **on the invocation line**:
`--model <provider>/<model>` plus inline `PI_SMOL_MODEL` / `PI_SLOW_MODEL` /
`PI_PLAN_MODEL`. Container env can only ever carry the agent's default (it is
rendered per agent, not per ticket), so the line is what makes a pinned plan —
and an account signed in since the last roll — actually take effect. `doctor`
reports which plan the agent codes on, so an agent debugging an unexpected model
has something to read.

## Git hosts, the operator's choice

Admin → **Git hosts** lists the git providers this instance works repositories on (`git_hosts`, talaria-git-hosts). Operators choose their providers: add each host the agents' repositories live on, of a kind Talaria has an adapter for:

- **GitHub** — github.com or a GitHub Enterprise Server (its REST API is derived as `<server>/api/v3`, or set it). Connect a **GitHub App** (recommended — short-lived installation tokens, per-repo installs) or a **fine-grained PAT**; the *Setup guide* modal walks every field on GitHub's actual forms. The App ID, private key and installations, or the token, are the host's connection dialog. Adding a GitHub host opens it, a host that is not connected ends its row in **Connect** (one whose connection fails, in **Reconnect**), and the host's own dialog has the same button. Settings search finds the tab under *github*. The App key or PAT is sealed on the host's row (secretbox) and never renders back.
- **Forgejo / Gitea** — one adapter for both (`<server>/api/v1`). The host names a **workspace secret** (Admin → Secrets) that holds an access token, and optionally its username: a workspace credential, whose *Spendable at* list names the host, with no use limit (the connection reads it on every pass of the job sweep; the opened token is kept in process memory for five minutes, and each read is audited as `git-host`). A Forgejo token cannot be scoped to one repository, so give it to a bot account that sees only the repositories agents work on.

Each host is an origin (`https://host[:port]`, plain `http://` only to this machine's loopback) — git and the credential helper name a host by its origin, so there is one host per origin. **Test connection** asks the host, live, who the connection acts as and which repositories it reaches. A host that a grant, a job, a request or a plugin still names cannot be removed; the card says what holds it.

**What a GitHub App asks for, and what each installation has accepted.** The App is the ceiling, not the grant: give it every permission any agent here should ever use (the *Setup guide* lists them), because Talaria mints each token for one repository and narrows it, so nothing the App holds reaches an agent by itself, and nothing the App lacks can be given. When an App gains a permission, GitHub asks an owner of every account it is installed on to accept it, and until they do the installation does not hold it. Talaria keeps what it last read in `git_host_installations` (talaria-git-hosts' holdings): per installation the App's ask (`GET /app`), what the installation accepted (`GET /app/installations/{id}`), its repository selection, whether it is suspended, its settings page on GitHub, when it was read, and why the last read failed (the last good answer stays). It is read again every ten minutes (the `git-host-holdings` job, leased), after GitHub refuses a mint with a 422 (at most once a minute per host and process), whenever an admin adds or changes the host, and on the card's **Refresh**. Each GitHub read gives up after 20 s and is recorded as failed, one host's refresh never waits on another's, saving a host waits at most 30 s for its refresh before answering, and of two refreshes that overlap the record keeps the read that began later, whichever finishes first. A GitHub App host's card has a **Permissions** disclosure listing, per installation, *App asks for*, *Installation accepted* and *Waiting for org-owner approval*, with the link where an owner accepts, and its dot turns gold while anything is waiting. What an installation accepted is drawn as a fact, never in the success tone: it is the most an admin may grant an agent, and no agent's token carries any of it until an admin does (Agent policy → GitHub access, linked from the dialog). The card measures against the App's ask as `GET /api/workbench/git-hosts/{id}` reads it live, so a permission just added to the App shows as waiting at once; the installations themselves come from the record, never from a live read. Two admin alerts read the same record and never GitHub: *a GitHub App permission change is waiting for org-owner approval*, naming each installation and what it has not accepted, and *GitHub permissions unknown*, for a selected installation never read, whose last read failed, or whose last good read is over half an hour old. When a read shows an installation no longer holds a permission, every token the api process keeps for it that carries that permission is revoked on GitHub (`DELETE /installation/token`) and an audit row is written (`github.installation_permission_lost`, and `github.token_revoke_failed` when GitHub does not confirm a revoke). Another api process's cached tokens are not reached by that revoke yet; they expire within the hour.

An install from before the registry needs no action: the migration moved the one GitHub connection (`app_settings.github_config`) into a `github` host row, its repo-creation orgs onto the row, and backfilled every workbench row that names a repo to that host. A fresh install gets the same row unconfigured, which an operator who works only elsewhere removes.

Connecting a host grants nothing by itself. **Repo access is an explicit per-agent grant** — `(agent, host, repo)`, picked in the agent's GitHub access (its own section, or Agent policy → GitHub access), validated against each host's reachable pool; the same `owner/name` on two hosts is two repositories. Per-repo **flow** config sets which branch PRs land on (blank = the repo's default). Talaria's job ends at the pull request: how that branch is then reviewed, promoted or merged belongs to the repository's own branch protection and CI, not to anything Talaria assumes.

**Branch protection on every granted repo is required, not optional.** The per-repo rule (`branches_only`, the base branch, an optional prefix) is asked by a `pre-push` hook rendered into the sandbox, and it refuses the configured base, the repo's default branch and `main`/`master`/`rc` with the rule's own sentence. That is a client-side hook: git skips it on `--no-verify`, and the credential the sandbox's credential helper hands git — on GitHub an installation token scoped to the one repo and carrying the agent's set on the host (by default `contents: write`, `pull_requests: write` and `metadata: read`; see "GitHub permissions per agent" below); on Forgejo the host's own token — is still a credential that can push. The hook sends the remote's host with the repo, so the rule it asks about is the grant on that host. It checks where git is actually pushing (the location git hands the hook, so `git push https://…/owner/repo.git HEAD:main` and a remote's `pushurl` are checked too), and it buffers the refs before it runs the repo's own `pre-push`, so a repo hook that reads them cannot leave the gate none. The rule tells the agent what the law is and logs the attempt; the repository's own protected-branch settings are what make a base-branch push impossible. A repo a free plan cannot protect is a repo whose base branch a prompt-injected job could reach; grant such repos knowing that.

**The credential door.** The sandbox's credential helper asks `/api/secrets/git-credential` over the agent's own key, and the door answers in this order. The caller must be a proven agent (its own key, never the org-wide legacy one) whose **Developer Agent switch** is on — the same check that grants the Workbench at the gateway — so an agent whose switch is off gets no git credential, whatever grant rows or secrets it still holds, and the push check (`/api/secrets/git-push-check`) refuses it the same way. Both answer with a sentence that names the switch. The pre-push hook prints it, and so does the credential helper where the image has curl. On a host registered in Admin → Git hosts, the repo git names must be on the agent's grant list there **before** any credential is opened: a workspace secret spendable at that host still answers first, but only for the agent's granted repos, so a PAT pinned for github.com no longer answers for every repo it happens to reach. It answers under no other name either. A *Spendable at* list covers subdomains and names a host without its port, so a secret whose list covers any registered host answers only through that host's grant check: an ask for `api.github.com`, for a registered origin's hostname without its port, or for another host on the same list gets nothing from it. A host nobody registered is answered by the workspace store alone, as before, from the secrets that cover no registered host. Then the host's own login: on GitHub an installation token for the one repo, minted for this agent alone, carrying the agent's set on the host met with what the installation holds and nothing else (see "GitHub permissions per agent" below). Every token the door hands out is audited as `git.credential` (actor: the agent): one row per agent and token — on a mint, and on the first time a token is handed to that agent (a row that fails to write is written on the next serve) — never one per helper call, since git asks on every fetch and push. The row says where the credential came from (`source`: `git_host` or `workspace_secret`, with the secret's name), the host and repo, and for a GitHub App token its installation, what it carries, what GitHub put on it unasked (`added`), the shortfall (with `shortfallWhy`, GitHub's own words, when GitHub refused organization keys on the token) and whether this call minted it. It never holds the token: `hashed_token` is its SHA-256, base64-encoded, which is exactly how GitHub's audit log records a token, so an operator can follow it there.

**Talaria never asks GitHub for a token wider than the ask** — an agent's set, or one of the platform's own narrow asks. Before minting, Talaria reads what the App's installation holds — from the record above when its last read is good and under half an hour old (kept a minute per process), else from GitHub (`GET /app/installations/{id}`, kept five minutes per process) — and asks for the ask met with it: an installation that lacks a permission gets a token for the rest, and the gap is logged. A refused mint is never retried without its permissions block, which would hand back everything the installation holds. Nor is an empty block ever posted: an ask that comes to nothing fails before GitHub sees it. On a 422 the holdings are read once more and the mint is retried if that changes the ask. A 422 that does not, on an ask carrying organization keys (`members`, `organization_*`, …), is retried once without them: GitHub may refuse an organization permission on a token for one repository, and the agent then gets the rest, with the organization keys as its shortfall and GitHub's message beside them, never a failed credential. Otherwise the mint fails with GitHub's own message and what the installation lacks. Every token GitHub returns is checked: one that covers anything but that one repository, or carries an asked permission above the asked level, is revoked on GitHub (`DELETE /installation/token`) and never used. A permission GitHub puts on the token without being asked is kept, and Talaria never asks for it: `metadata: read`, which GitHub puts on every token, silently, and any other as `added`. The mint logs it, the `git.credential` row records it, Check token and the agent's GitHub access say "GitHub added" with the key, and Check token never lists such a key as missing from the token. On a host with several installations a repo goes to the installation the repository listing shows it under; a repo the listing does not show (it stops at five pages per installation) goes to the one GitHub names for it (`GET /repos/{owner}/{repo}/installation`). A repo no selected installation covers is refused rather than minted on the first, and when GitHub cannot be asked the error says so. Two api-side callers still mint installation-wide tokens, which never leave the api and are logged with their purpose: the repository listing and repo creation.

### GitHub permissions per agent

An agent's GitHub token carries **its set on the host**: per agent and per host, not per repo, applying to every repo the agent is granted there (`agent_github_permissions`, talaria-git-hosts' `permissions`; `workbench_repos` stays the repo gate). The set is the agent's whole set, not something added to a base. An **admin** may name any permission GitHub's App catalog knows, at any level GitHub takes it at — repository keys and organization keys alike, `administration`, `secrets`, `workflows` and `organization_secrets` included — narrower or wider than the default. With no set, the agent carries the **default**, `contents: write`, `pull_requests: write` and `metadata: read`, which is what every agent's token carried before sets were per agent. The agent spends its token itself: git push, and the GitHub API with `gh` or curl for whatever the set allows. talaria-github's `CATALOG` lists the repository and organization keys with their levels; it is the only check a set passes, and a key GitHub adds is a line there.

- **Who decides.** `GET /api/workbench/github-permissions/{agentId}` shows, per host the agent holds a repo or a set on, what it carries and whether that is the default; each key with its scope and whether the installation that mints the agent's tokens holds it; what the host's App asks for (from the holdings record); each installation the host uses (`installations`: what it holds, what it has not accepted yet, and its page on GitHub); and each granted repo with its installation, what that installation accepted and the shortfall — beside the default and the catalog. The agent's managers and fleet readers read it; `canEdit` is an admin's. `PUT` with `{host, from, to}` is **admin only** ([PERMISSIONS.md](./PERMISSIONS.md#agent-managers)) and a compare-and-set: `from` is what the editor read (`null` for the default), and a write that finds anything else answers 409 with what is there now. `to` is the whole new set, or `null` to put the agent back on the default (its row goes). A key the catalog does not know, or a level GitHub does not take it at, is a 400; nothing in a set is refused otherwise. One more 400 is deliberate, beyond the catalog: an empty set. A token asked for nothing is never minted, so it would leave the agent's grants saying it may push while its door hands it no credential; taking an agent off a host is removing its repo grants there. The answer's `notes` say, without refusing, what the App does not ask for yet and that organization keys ride only where GitHub takes them on a token for one repository. A host whose token cannot be narrowed (a PAT, a Forgejo token — `GitHost::narrowing` is `HostWide`) takes no set, and the PUT says why: its own token decides. Each write is a `workbench.github_permissions` audit row in the same transaction, with the set before and after and whether each is the default.
- **The token.** The credential door asks for the agent's set (or the default), met with what the installation holds; what the installation does not hold is the shortfall, logged and recorded in the `git.credential` row. It files the token under the agent (two agents on one repo are two tokens), and after a mint reads the grant, the Developer switch and the agent's set again: when they changed while the mint was out, the fresh token is revoked and the agent gets nothing (the grant or the switch went) or one more mint against what it may carry now.
- **Taking it back.** Narrowing an agent revokes the tokens it already holds: an admin narrows its set (every token of the agent on the host), a repo grant is removed (the agent's tokens for that repo), the Developer switch goes off, or the agent is retired or deleted (every token of the agent). Each token is dropped from the cache and revoked on GitHub (`DELETE /installation/token`). Tokens are cached per api process, so the process that made the change revokes its own and broadcasts `{host, agent, repo, why}` on the Redis topic `git:token-revoke`; every api process subscribes at boot through its realtime hub and does the same. Each process that revoked something writes `github.token_revoked`; a revoke GitHub did not confirm writes `github.token_revoke_failed`, and an admin alert says so for the hour such a token can still live. A widening needs no revoke: the next ask is for a new set, and mints a new token.
- **Ahead of GitHub.** An admin may set a permission the installation has not accepted yet (the App does not ask for it, or an org owner has not approved it). No token carries it until then; the rest of the set still rides. An informational admin alert names each such agent, its repos and what is missing, and opens Agent policy → GitHub access, where each agent's editor says per permission what the installation holds and where an owner accepts it. When a holdings refresh shows the installation accepted it, each agent it became effective for gets a `workbench.github_permission_activated` row.
- **Where it is set.** Agent policy → **GitHub access** (`/admin/github`, admins; search finds it under github, permissions, token, workflows and repositories, and Git hosts has a row that opens it) lists the requests waiting and every agent, Developer agents first. Each row gives its permission set (default or custom), its repositories and one state read from its tokens, never from what the installation holds: Carries its set, Missing permissions, Not checked, Refused, Workspace secret, Host token, No repositories, Developer off or Retired. Above them, per GitHub host, is what the installation accepted that no agent's set names. Opening an agent (`/admin/github?agent=<id>`) shows one editor, the same one the agent's own **GitHub access** section shows; the roster's ⋯ menu and the Developer agent row on its Overview open that section. The editor holds:
  - the agent's open permission requests, first, decided in place, and its new-repository requests, pointed to Git hosts;
  - the Developer switch;
  - its repositories, branch rules and project variables (which belong to the repository, for every agent in it);
  - per host, every GitHub App permission as a None / Read / Write control (only the levels GitHub takes), grouped Repository and Organization, showing its set by default with a field that finds any permission, each saying what the installation holds and what the agent's last token carried, or that GitHub added it unasked;
  - **Check token**, and each repo's last token;
  - the workspace secret that answers git there ahead of the App, when one does, with Revoke from the agent when it is granted to the agent directly.

  Every permission change, and every change to its repositories and branch rules, is a PUT from what the editor read, and a 409 re-reads and says what changed. Admins edit permissions, check tokens, decide requests and revoke a secret. The agent's other managers change its switch, repositories and branch rules, and read the rest. A host whose own token decides (a PAT, Forgejo) says so and offers nothing to edit.
- **What the agent is told.** `list_repos` and `doctor` say, per granted repo, what its token carries and what it falls short of (see "The job lifecycle" below), and the agent-shipped skills say how to spend it on the API ("The GitHub API, from the sandbox").
- **Asking for one.** An agent whose token lacks a permission asks with `request_git_permission(repo, host?, permissions: [{name, level}], why, taskId?)` (talaria-git-hosts' `requests`, `workbench_permission_requests`). It is refused only for a key or level GitHub's catalog does not know, a repo the agent is not granted, or a host whose own token decides (`HostWide`); no key is the agent's to be refused, and there is no cooldown or cap. Each permission is filed `pending`, or `awaiting_github` when the agent's set already carries it and only the installation lacks it; one its set carries and the installation holds is answered as carried, and nothing is filed. There is one open request per agent, host and permission (a partial unique index): asking again appends the new words and evidence to it (keeping the newest 4000 characters and the newest 20 raises' evidence; nothing is refused for asking again), raises its level when it asks for more, and sends one that waited on GitHub back to `pending` when the agent's set no longer carries it. The request names the repo where the need arose, lands as a line on the ticket it was asked from and keeps that ticket (a repeat ask from another ticket says there that the decision lands on the first; the answer says where, or that only `list_repos` will show it when no ticket was named), and is an approval in the census (`git_permission`, an admin's to decide, bounded to the ticket's board, announced on raise), which opens the asking agent's editor (`/admin/github?agent=<id>`). **Agent policy → GitHub access** lists the open requests, each decided in its agent's editor there (Git hosts keeps a row that counts them and links there) (`GET /api/workbench/permission-requests`, admin by session, and only an admin who may read that board's work is shown what the agent wrote; any other admin sees that one waits). `PUT {id, action: approve|deny, level, note?}` decides it. `level` is the level the decider was shown, required to approve: an agent that asked for more since gets a 409, never a grant nobody confirmed. **Approve** locks the agent's grants on the host (a 409 when it holds none any more), merges the key at that level into its set on the host (from the default when it had none) and writes `workbench.github_permission_grant`, all in one transaction, and the request is `granted` when the installation that mints the repo's token holds it, `awaiting_github` when it does not; **deny** writes `workbench.github_permission_deny`; on a request waiting on GitHub it closes it as `withdrawn`, what is in the set stays there, and its note tells the agent so (`denied` would say the set lacks it). Either way the ticket gets a line with the note, and the agent's managers a `git_permission_decided` notice naming the agent, the permission, the host and the outcome, never the agent's words. The page's approve confirmation names every repo the agent holds on the host. Its "post my note in the ticket thread", checked by default, is the decider's own message in the ticket's room, through the chat door, so the agent may answer it; its **Restart**, offered when the ticket is Blocked, is the board's own move into the first working column. Nothing moves a ticket or starts an agent turn by itself. Every holdings refresh settles what waits on GitHub: a request whose permission the installation now holds becomes `granted` (`workbench.github_permission_request_granted`), and one whose permission an admin took back out of the agent's set first is withdrawn (`workbench.github_permission_request_withdrawn`); each gets its ticket line and notice. A grant write that leaves the agent with no repo on a host withdraws its open requests there in the same transaction. The agent reads every open request however old, and every one decided in the last 30 days, with its status and the decider's note, in `list_repos` (`permissionRequests`).

**The grants editor.** `PUT /api/workbench/repos/{agentId}` keeps the grants an agent holds on a host whose reach could not be read (it used to drop them), writes one `workbench.repo_grant` audit row per change with every repo added and removed (each with the set an admin gave the agent on its host, when one did), and revokes a removed grant's tokens. It is a compare-and-set: `from` is what the editor read, `{repos, rules}` (the GET's `granted` and `rules`), and a write that finds the agent holding anything else (another manager wrote meanwhile, or an approval added a repo) answers 409 with what is there now as `current`, in the same shape, and writes nothing. The grants and the rules of the repos still granted land in one transaction under the agent's lock, which an approval's grant takes too. `from` is required: a write without it is a 400 and writes nothing, so a caller that never read (a tab still running the bundle from before the compare-and-set) is refused instead of putting back what another manager changed. The editor's `from` is the read its change was built on, never a newer one: a refetch between a rule edit and its save leaves the edit's `from` at the read it was made against, so the save gets the 409. The GitHub access editor sends `from` on every write, and a 409 re-reads and says what changed. Approving a repo request adds that one grant and leaves the rest as they are.

**What remains.** The pre-push hook is advisory (`--no-verify` skips it). A token in the sandbox is readable by model-authored code until it expires, within the hour, and carries everything the agent's set and the installation allow: an admin who gives `administration`, `secrets`, `workflows` or an organization key gives it to that code. A revoke is the only way to end a token sooner: a broadcast missed while Redis was unreachable leaves another process's token alive until it expires, and whether GitHub ends a stateless `ghs_` token on `DELETE` is not yet probed. The repository listing and repo creation still mint installation-wide tokens inside the api.

## The job lifecycle (why git never gets messy)

Agents **never run raw git against origin**. The workbench MCP (a Talaria-owned server in the MCP registry, granted by the Developer Agent switch) owns the lifecycle:

- `doctor`: end-to-end self-diagnosis: the Oh My Pi harness (it runs `--version`, then one short model call through omp to the gateway, from a shell stripped of what Hermes strips from the agent's terminal, so a harness that starts but cannot authenticate reads as broken; the call is skipped, and the answer says so, when the agent's jobs run on a coding subscription instead of the gateway, or when the steps before it have used most of the 300 s Hermes gives an MCP call), GitHub, repo grants, omp's model roles, config paths. It asks every host the agent's repos live on whether its connection answers, and lists the grants with their hosts when they span more than one. Then one line per granted repo says where git's credential comes from there and what it carries, from the record and with nothing spent (talaria-git-hosts' `token_view`): a workspace secret granted to the agent and spendable at the host answers before the host's own login, so the line names it and claims nothing about what it carries; a GitHub App token carries the agent's set met with what the installation that mints it held at the last refresh, and the line names the shortfall, or says the installation is not on record yet; a PAT or Forgejo host says its own token decides.
- `list_repos`: the agent's granted repos + omp's model roles. Each grant is `{host, repo, github}`: `github` is null on a host that is not GitHub, and otherwise `{narrowing, carries, shortfall, api}` — `narrowing` is `perRepo` (a GitHub App token for this repo alone, with the agent's `set`, `isDefault` and the `installation` that mints it; `carries` and `shortfall` are null while that installation is not on record), `hostWide` (a PAT: `why`), or `workspaceSecret` (that `secret` answers git first). `githubApi` says how the agent spends that token on the API (below); a read that failed is `githubError`, never a grant that looks like another host's.
- `start_job(repo, taskId, effort, plan, host?)`: `host` is needed only when the same `owner/name` is granted on two hosts (`list_repos` answers `grants: [{host, repo}]`). Talaria cuts `talaria/<ticket-ref>-<slug>` (or, when the repo grant carries a configured branch prefix, `<prefix>/<ticket-ref>-<slug>`, named to satisfy the repo's own branch rules so its pushes are accepted) from the flow's base branch, records the job (one live job per ticket — started, queued or awaiting approval), and then **provisions** the job (see "Provisioning: a job starts ready" below): it clones that branch into the job's workdir (the host's plain clone URL, `https://github.com/<owner>/<repo>.git` or `https://git.example.com/<owner>/<repo>.git`, with no credential in it — the sandbox's credential helper asks Talaria at git time), installs the toolchain and the harness, and checks them. The answer carries `provision` and, once it is ready, the harness lines; there is no clone URL for the agent, which never clones.
- `prepare_env(jobId)`: provisions the job again — how a repo declaration the agent just fixed takes effect, or a transient failure is retried (see "Dev environments" below).
- `job_status(jobId?, retry?)` — your jobs, each with its branch, workdir, `provision`, the harness lines once that is ready, and the PR's URL and number once one is open. It provisions a started job that never was and takes over a provision whose run died; `retry: true` provisions a failed one again. Asked about one job that is still provisioning, it waits up to a minute.
- `finish_job(jobId, summary)` — verifies the branch has real commits, then opens the PR with a templated ticket-linked body (title from the ticket ref, plan + summary inside, the acting agent named) and records its number on the job. When the branch already has an open PR (a revise round), that PR is kept: the pushes already updated it, the summary is posted on it as a comment, and the ticket gets `workbench PR updated`. `abandon: true` closes out a dead job from any live state; on a resumed job it ends the revise round and puts the job back on its open PR.
- `pr_status(jobId)` — read-only: the job's PR state (open, closed or merged), each check run's and commit status's conclusion with one verdict (`passing`, `failing`, `pending`, `none`, or `unknown` when they could not be read), and the review decision from each reviewer's latest review (`approved`, `changes_requested`, `commented`, `none`). Every call underneath is a GET; it never merges, comments, approves or re-runs. The answer is the same shape whatever the host. On GitHub it reads with a token narrowed to `pull_requests`, `checks`, `statuses` and `metadata` (all read), so the GitHub App needs **Checks** and **Commit statuses** read permission for a private repo's CI to show. An installation that lacks one gets a token for the rest (Talaria never asks for a wider one), and the answer says which permission is missing. On Forgejo the checks are the head commit's commit statuses (Forgejo Actions and any CI report there; a `warning` reads as passed), and the reviews map onto the same decision.
- `request_repo(org, name, why, …)` — asks for a new repository; see "Repo creation" below.
- `request_git_permission(repo, host?, permissions, why, taskId?)` — asks an admin for a GitHub permission the agent's token lacks; see "GitHub permissions per agent" above.
- `request_app_install(repo, ref?, why?, taskId)` — asks for the Talaria app in one of the agent's granted repos to be installed; see "Plugins" below.
- `plugin_status(slug?)` — read-only: a plugin the agent maintains; see "Plugins" below.
- `app_harness_fitness(slug)` — read-only: a maintained plugin's harness columns in Models → Fitness; see "Plugins" below.

**Revise rounds keep their PR.** When a reviewer or the QA judge bounces a ticket, the agent calls `start_job` on the same ticket again. If its newest job for that repo is `pr_open`, the PR is still open on its host, and the branch still obeys the grant's branch law, that job is **resumed**: the same row goes back to `started` (or queued, or awaiting approval for heavy effort) with the new plan, the same branch and the same workdir, where the earlier round's checkout usually still is (`finish_job` stops its builds and keeps it). The answer carries `resumed: true` and the PR's URL and number. The agent pushes its fixes to the branch, which updates the PR, and `finish_job` keeps that PR rather than asking the host for a second one (GitHub refuses a second open PR for the same head with a 422, Forgejo with a 409). Anything else, such as a merged or closed PR, starts an ordinary new job. Talaria still never merges, promotes or sequences branches: it reads the PR and leaves the decision to a person.

**A rewind attempt works its own job.** A run with `rewound_from_run_id` set gets the job its rewind allocated when it calls `start_job`, with its own workdir and a branch ending `-a<attempt>`. This branch of `start_job` runs ahead of the one-live-job refusal and cuts no branch, because the restored commit could not push over one cut from the default branch's tip. Provisioning keeps the restored checkout, checks the toolchain and harness, and only then hands out the harness lines. The agent's other jobs on the ticket move to `superseded`, and `superseded_by` names the current job. `finish_job`, `prepare_env` and the pre-push check refuse a superseded job, and name the current one. `job_status` and `pr_status` still read it. The sweep keeps a superseded job's workdir while a `run_checkpoints` row names it, and clears it with its ticket's other jobs after that.

The same sweep then runs the **plugin maintenance pass** (see "Plugins" below): it reads each plugin's open PRs, its branch, its build and its harness evals, and writes only to Talaria's own tickets and approvals.

**Teardown is the platform's, not the agent's.** When `finish_job` opens the PR, Talaria stops every process still running in the job's workdir and removes the job's `.talaria/env` (the checkout stays for a revise bounce; the project env comes back when the resumed job is provisioned again). Abandoning removes the workdir outright, with the job's harness dir. A provision still running when its job ends stops at its next step and writes nothing more into the sandbox. The `workbench-job-sweep` (every 10 minutes) covers what never calls a verb: a `started` or awaiting-approval job whose ticket reached a done column or was archived is abandoned, and it and any `pr_open` job on a closed ticket lose their workdir. A job with no ticket has no ticket to close it, so time does: `started` or awaiting-approval and untouched for seven days is abandoned and removed; a job still `queued` after a day is abandoned (it never had a workdir). `workspace_cleared_at` marks a job whose workdir is gone.

A cap refusal and a "no commits yet" refusal name the job id, branch, and workdir — finish or push there; retrying the same call does not change the answer. `jobId` is the uuid `start_job` returned, not a ticket ref. Omitting `effort` means `standard`, and `standard`/`heavy` are refused without `plan`.

Git in a job workdir asks Talaria for a credential. A checkout outside that workdir only gets one when git names the repo — the helper reads `origin` when git omits the path, and on a registered host an ask that names no repo gets nothing.

**The GitHub API, from the sandbox.** The token git gets for a repo is the agent's GitHub API token for that one repository, carrying what `list_repos` says. The agent reads it per command through `git credential fill` for the repo's path (the rendered gitconfig sets `useHttpPath`, so the helper sees the path and the door its grant check), and spends it in the same command, in a subshell — never printed, exported or stored, and never under `curl -v`, `--trace` or `set -x`, which print it; `git credential fill` run bare prints the token into the transcript:

```sh
( TOKEN=$(printf 'protocol=https\nhost=github.com\npath=OWNER/REPO.git\n\n' | GIT_TERMINAL_PROMPT=0 git credential fill | sed -n 's/^password=//p'); [ -n "$TOKEN" ] || { echo 'no GitHub token for OWNER/REPO' >&2; exit 1; }; curl -sS -H "Authorization: Bearer $TOKEN" https://api.github.com/repos/OWNER/REPO/pulls )
```

It is one line because it is one tool call: a harness that ran the read and the call as two would send the second with an empty `$TOKEN`. `GIT_TERMINAL_PROMPT=0` makes a declined ask end the read instead of waiting on a username prompt, and the guard then stops the call under the helper's reason (`TOKEN=$(…)` itself succeeds, empty), rather than letting it go out as `Bearer ` and come back a 401 that explains nothing. `GH_TOKEN="$TOKEN" gh api …` in place of curl reads the same token where `gh` is installed; the workbench image does not ship it. The workspace AGENTS.md (talaria-fleet-render's `api_call_example`), the talaria-toolkit skill and list_repos' `githubApi` teach this line, and fleet-render's test runs it through git and the rendered helper. A permission the token does not carry is the agent's to ask for (`request_git_permission`), and an admin's to give. An organization key the set names rides only where GitHub takes it on a token for one repository: where it does not, the mint goes without it and the credential's audit row says why, and `doctor` tells the agent a 403 on one is GitHub's limit, not a permission to ask for again.

**Attribution:** commits are authored as the agent (`Analyst (Talaria agent) <analyst-engineering@agents.talaria.local>` — provisioned git identity per sandbox), so history and blame show who did the work. API-level actions (branch/PR/merge) show the App's identity; PR footers name the acting agent.

**Persistence:** harness session state (Oh My Pi's agent dir, the npm cache, Playwright browsers) lives on the agent's state volume, surviving restarts and rolls, so a session can be resumed later. The volume is named for the agent's department, and a department is one agent's: no two agents share one (see [ARCHITECTURE.md → The fleet](./ARCHITECTURE.md#the-fleet)).

## Repo creation

An agent that needs a repository that does not exist yet, such as a new Talaria app, asks for it with `request_repo(org, name, description, why, visibility?, appSlug?, taskId?, host?)`. Nothing is created until an admin approves.

- **Where.** Each host card in Admin → Git hosts lists the orgs where agents may ask on that host (*Repo creation orgs*; empty turns it off there). The request goes to the host whose list holds the org (`host` picks one when two hosts list it). On GitHub, creation needs the **GitHub App** connection, installed on that org with the org's **Administration** permission; a personal access token cannot create org repos here, so on a PAT host `request_repo` is refused. On Forgejo, the token's account creates repos under itself or under an organization where it may create repositories.
- **What the agent learns first.** `doctor` answers `repoCreation: {possible, orgs, hosts: [{id, name, kind, orgs, possible, reason}], reason}` and a check line, so the agent knows which hosts take requests, for which orgs, before it asks. `request_repo` is refused up front, with the reason, for an org on no host's list, on a host whose connection cannot create repos, or for an org where the host says it cannot (GitHub: the App is not installed there, or that installation is not selected; Forgejo: no such org, or the token may not create in it).
- **What the request records.** The org and name, the agent's description and reason, the ticket, `visibility` (`private` unless the agent asks for `public`), the app slug when the repo will hold a Talaria app, and the **responsible user**: the person the agent answered to when it asked (the attribution ladder: the assistant's owner, the person chatting with it, or whoever hired it).
- **The decision.** The pending request shows in Admin → Git hosts (with its host) and in the approvals inbox. **Create + grant** checks the host's org list again, creates the repo on that host at the visibility the approver picks (the agent's choice is the default) and grants it to the requesting agent on that host. On GitHub the token comes from the installation GitHub names for that org (`GET /orgs/{org}/installation`), never from whichever installation happens to be first, so a multi-org connection creates each repo with the right org's credential. **Reject** takes an optional reason, which is stored on the request and posted on the requesting ticket.
- **Branch protection.** **Protect default branch** is ticked on every request, and the approver can untick it (`protect: false` on the PUT). Ticked, the approval protects the default branch against force-push and deletion and nothing else — no required reviews, no required checks, no bypass list. On GitHub that is a repository ruleset, *Talaria: protect the default branch* (`~DEFAULT_BRANCH`), written with the same installation token; on Forgejo a branch protection rule on the default branch that leaves pushes open to every writer. How the branch is reviewed and merged stays the repository's people's call. GitHub refuses rulesets on a private repo in an org on the free plan, and an App without the repository **Administration** permission cannot write one; either way the repo is still created and granted, and the answer, the request row (`protected`, `protection_note`) and the ticket line say the branch is not protected and why.
- **What the agent learns after.** The approval or rejection is a line on the ticket (an approval's line says whether the default branch is protected), and `list_repos` returns the agent's requests from the last 30 days with their status and the approver's note. An approved repo appears in `list_repos`' granted repos.

The new repo starts with an initial commit. When its protection was refused or unticked, protect its default branch on its host as for any granted repo: branch protection is required (see "Git hosts, the operator's choice" above).

## Plugins

A **plugin** is an installed Talaria app that a Developer Agent built in a repo it was granted, for a person, and keeps maintaining. The record (`plugins`) names the maintaining agent, the person it is for, the board its maintenance tickets go to (the board of the ticket that started it), the git host its repo is on (`git_host_id`, a registered host — the one its install request named), and the admin's **update policy**. Where its code comes from — repo, branch, installed commit — is the app's source record (`app_sources`, [APPS.md](./APPS.md#lifecycle)); the plugin row links to it and goes with it on uninstall.

- **Asking.** Once the app's PR has merged (a person merges it; Talaria never does), the agent calls `request_app_install(repo, ref?, why?, taskId)`. The repo must be one of its granted repos, and `taskId` is required: the ticket's board takes the plugin's maintenance tickets, and the ticket's first human assignee (else its creator, else the person the agent answers to) is who the plugin is for. A repo already installed here is refused (a merge reaches it as an update), and so is a second pending request for the same repo. The request shows in **Manage → Apps → Installed** and in the approvals inbox (kind `app_install`, an admin's to decide, its text bounded to the ticket's board like `repo_request`).
- **The decision.** **Install** runs the same credentialed install as Install from Git (a read-only token scoped to that repo; [APPS.md](./APPS.md#lifecycle)) at the default branch or the requested ref, then records the plugin. Approval installs and nothing more: the app lands **disabled**, and enabling it and granting its surfaces stay admin steps on its card. Kept data from another repository under the slug answers 409 and leaves the request pending until the admin picks **Adopt it** or **Wipe it first**. **Reject** takes an optional reason. Every outcome is one line on the requesting ticket: installed (the slug, the commit, and whether it built), the install's error, or the rejection and its reason.
- **Reading it.** `plugin_status(slug)` answers the installed commit, the commit its branch points at now (`updateAvailable`), the repo's open pull requests with each one's checks verdict and review decision (the same read `pr_status` makes; the first ten get their checks), whether the app is enabled and its build loads (`app.build`, and `app.broken` when talaria.json is refused — an `sdk` range this host is outside of names the version it needs), and the host's harness report. With no slug it lists the agent's plugins and its install requests from the last 30 days. Every call is a read: it never merges, updates, rebuilds or enables anything, and an agent may read only the plugins it maintains.
- **Manage → Apps.** A plugin's card shows its maintainer, the person it is for, its board and ticket, and its update policy; an admin changes the policy there (`PUT /api/admin/apps {app, updatePolicy: "approve" | "auto"}`, audited). `approve`, the default, means every update waits for an admin's approval; `auto` means the maintenance pass applies it as soon as it sees it.
- **Request a change.** Every plugin's card has **Request a change**: what the person writes becomes a ticket on the plugin's board, assigned to its maintaining agent and created by the person asking (`POST /api/admin/apps/change-request {app, request}`; an editor of that board or an admin). The first line is the title.
- **Its harness evals.** `app_harness_fitness(slug)` reads the plugin's columns in Models → Fitness (`app:<slug>/<harness>`): each swept model's band and reason, the harness's own scores for the most recently swept models, and the host's harness report. Every call is a read; it never runs a sweep.

### The maintenance pass

The `workbench-job-sweep` (every ten minutes) runs one pass over every plugin after its workspace passes. It never merges, pushes, comments on a git host or edits a repository: its only host calls are GETs, and the only update it ever runs is the one the admin's `auto` policy allows.

- **Pull requests.** For each open PR on a plugin's repo (the first ten), read from the plugin's own git host, it reads the checks verdict and the review decision — the same read `pr_status` makes. Failing checks, or a reviewer requesting changes, is a comment on the PR's ticket (the workbench job's ticket, else the plugin's) naming the failing checks and the reviewers, and, on a PR a workbench job opened, the maintainer is put back to work: assigned if it was not, the ticket moved out of review into the board's working column, and offered to dispatch, which starts its session unless one is live or a person stopped it on that ticket. A ticket a person parked elsewhere (intake, Blocked) stays where it is, and a PR somebody else opened is said on the plugin's ticket with nobody put on it. Each failure is reported once: checks once per head commit, a change request once per review, so a fix pushed under a standing change request does not wake the agent again (`plugin_pr_watch`). A closed ticket gets the comment and no resume. A PR that leaves the open list is read once more; a merge is a line on its ticket.
- **Updates.** When the plugin's branch points past the installed commit (a merged PR moved it), the pass raises an **`app_update`** approval (admin-only, bounded to the plugin's board) and says so on the plugin's ticket, naming the merged PRs. One update waits per plugin and follows the branch while it waits. **Update** in Manage → Apps runs the update (`PUT /api/admin/apps/update-requests {id, action}`): fetch, build and probe beside the live app, swap, and roll back if the new version fails. **Reject** takes a reason. On `auto`, the pass applies the update itself. Every outcome is a line on the plugin's ticket, and a commit an admin rejected, or one that failed to apply, is not raised again: the next merge moves the branch.
- **Notices.** A failed build, a talaria.json this host refuses, a break after a host upgrade, and an eval regression each become a ticket on the plugin's board, assigned to its maintainer, with at most one open ticket per plugin per kind (`plugin_notices`).
  - *Build failed*: the app's build fails, or its talaria.json is refused for any other reason.
  - *Host upgrade*: the app last built on one host build and fails on the next, or its manifest's `sdk` range excludes this host's SDK — the ticket names the range it needs and the version this host provides.
  - *Eval regression*: a cell in the plugin's harness columns in Models → Fitness got worse since the last pass (ready → workable or unfit, workable → unfit).

## Provisioning: a job starts ready

The agent never assembles its own workbench. `start_job` cuts the branch and then **provisions** the job, as the agent's user inside its sandbox, before handing out a single command (`api/crates/talaria-workbench-mcp/src/provision.rs`):

| Step | What Talaria does |
|---|---|
| `sandbox` | runs a command in the container (a container whose exec is broken fails here, naming it) and reads which render created it from its env (`TALARIA_SANDBOX_SHAPE`) |
| `clone` | clones the job's branch into `/opt/data/workbench/jobs/<jobId>` and gives the checkout the agent's git identity; an existing checkout (a revise round, a re-provision) is kept untouched |
| `toolchain` | installs what the repo declares or what detection finds (below), and writes the project env |
| `harness` | installs the bun and omp the harness channel verified (else the bootstrap pair; the previous verified pair when the current one will not install on this volume), then lays out the job's own harness dir `/opt/data/workbench/harness/jobs/<jobId>`: an `agent/` dir for `PI_CODING_AGENT_DIR` (linking the rendered `models.yml`, `mcp.json` and settings — never a copy, never a key) and the launcher `omp` |
| `preflight` | in the shell the agent's terminal gives (Hermes's stripped names unset): the launcher starts omp at exactly the version just installed, the agent dir is writable, the job's model is in omp's catalog, and the gateway's model list accepts the workbench key — no model call, nothing spent |

The launcher runs omp on the harness's own bun **by path** — inside a repo that pins an older bun, the PATH's `bun` is the repo's, and omp refuses it — with the repo's toolchain shims on PATH for omp's own commands, standing in the workdir with the project env loaded, and refuses in one sentence when the shell has no workbench key. The invocation lines start with it, so they run as given from anywhere.

The record lives on the job (`workbench_jobs.provision`): `state` `ready` / `running` / `failed`, every step with its time and note (and `attempts` when it took two), and on a failure the failing `step`, its `error` and the tail of its `output` — scrubbed first, string by string, because board members read it: credential-shaped text goes, and so does every secret value the sandbox was given (a project-env or fleet value under a credential-named key, or credential-shaped, at least 8 characters; every per-agent secret) — never a `CI=true` or `NODE_ENV=production`. A clone, toolchain or harness step that fails quickly is tried once more after ten seconds; a failure that took five minutes or more is not doubled. The clone goes to a temp dir renamed into place only once it has a `HEAD`, so a clone cut off by its timeout never reads as a checkout. omp installs are swapped in by renaming a symlink (`omp/<version>` → `omp/.<version>.<stamp>`): a running job keeps the install it started from, a sibling's install is waited for under a lock (never without it), and an install is pruned only once it has been RETIRED (swapped out, moved aside, or found no longer current — a `.retired` stamp, never the install's own age) for two days and no process maps it. `start_job` waits for most of an MCP call for it; a first-time toolchain outlasts that, and the answer says `running` with "poll `job_status`". The harness lines are handed out only once the preflight passed, so a broken harness is a failure on the job — in the `start_job` / `job_status` answer, on the ticket's activity, on the ticket strip and in `GET /api/workbench/jobs` — never something the agent discovers by running it. `job_status` provisions a started job that never was (one that was queued or awaiting approval — a resumed revise round starts with no provision, never the last round's), takes over a provision whose run stopped heartbeating, rebuilds a ready one made for an omp other than the pinned one or whose model has moved since its preflight (a ticket re-pinned, a role changed: the lines always name the model the preflight checked), and provisions a failed one again when asked (`retry: true`); `prepare_env` provisions again, which is how a fixed repo declaration takes effect. A failure the retry does not cure is the agent's to report, never to repair: `report_problem`, a comment on the ticket, and `report_outcome` with `errorMessage` — the ticket stays where it is until a person moves it. A stale sandbox (a container from an older render) is a warning on a provision that passes and the stated cause of one that fails: only a roll recreates a container.

## Dev environments

Agents run unprivileged in a stock image, so the platform sets up each job's toolchain rather than leaving the agent to hand-install rustup and linkers into its home. Provisioning's `toolchain` step (and `prepare_env`, which re-runs provisioning):

- **Toolchains through [mise](https://mise.jdx.dev)**, in user space on the persistent volume, so the agent's jobs share one download of each version. A repo's own `mise.toml` / `.tool-versions` is used as is. Otherwise the versions come from the files each ecosystem already keeps: `rust-toolchain.toml` (plus mold when `.cargo/config.toml` links with it), `.nvmrc` / `.node-version` / `package.json` (node, and bun or pnpm from `packageManager` or the lockfile), `go.mod`, `.python-version` / `pyproject.toml` / `uv.lock`, `.ruby-version`, at the repo root or one directory down. Detected tools go to a `mise.local.toml` that `.git/info/exclude` keeps out of commits.
- **OS packages through apt, as root**, only for names the repo lists in `.talaria/workbench.toml`, and only from the image's Debian sources. The agent itself never gets root — and root never reads the repo: the scan that finds those names runs as the agent's own user, reads only plain files whose real path is inside the checkout (a symlink anywhere on the path, or a checkout that is itself a symlink, is reported under `skipped` and never opened), and the apt step runs only after every name has passed validation.
- **The project's env, per job.** A granted repo can carry an env store (KEY/value pairs set beside its branch rules in the workbench admin; values are write-only through the API and sealed at rest like every other secret). It reaches the sandbox in exactly one place: `<workdir>/.talaria/env` for the job working that repo, written as the agent (0600, its own file, piped through the exec's stdin, never a host file or a shell line) by provisioning's `toolchain` step once the checkout exists (an env file written earlier would leave the workdir non-empty and refuse the clone), and removed when the job ends — `finish_job`, abandon, and the sweep all take it; a resumed job gets it again when it is provisioned again. The job's launcher loads it for omp, and `prepare_env`'s answer carries `projectEnv` (the path, the count, and the `set -a; . <workdir>/.talaria/env; set +a` line that loads it). A checkout at the workdir root gets `.talaria/env` added to `.git/info/exclude`, so no `git add` can commit it. A job on repo A never sees repo B's env, and nothing is mounted fleet-wide. Values a model must never read belong in workspace secrets, not here: a project env is, by design, what the agent's build reads.
- **mise's shims on PATH** in the agent's own terminal, so `cargo`, `bun`, `go` and the rest resolve to the repo's pinned versions by directory (run them from inside the repo; outside it a shim answers "No version is set"). Hermes runs terminal commands with `HOME=/opt/data/home`, not the agent user's passwd home (`/opt/data`), so `prepare_env` writes its block into both: `/opt/data/.profile` and `.bashrc` are what Hermes sources when it snapshots a new terminal session (it expands `~` against the gateway's own HOME), and `/opt/data/home/.profile` and `.bashrc` are what `. ~/.profile` reads from a shell the agent opened before the call. The block carries mise's data dir and global config as absolute paths, so it resolves under either HOME. The harness's own `bun` is also linked into `/usr/local/bin` (below), for a shell that reads no profile at all.
- **The SDK kit, for a Talaria app.** A repo with a `talaria.json` at its root is a Talaria app — keyed on that file alone, never on the repo being Talaria's — and `prepare_env` installs the instance's SDK kit for it (a new app's repo, which holds only its README, gets a seed `talaria.json` from the agent first, and `talaria-app scaffold` writes the app around it): fetched by the sandbox as the agent (its own credential, from the container's env) from `GET /api/sdk/kit.tgz`, installed once per kit version on the department volume beside the harness runtime, and `talaria-app` linked into `/usr/local/bin` where the agent's terminal finds it. A repo that pins no node gets one, for the kit's checkers. The answer carries `appKit`. `prepare_env` also records the job's **eval session** — a random key the relay books to the job and its ticket, written to `<workdir>/.talaria/eval-session.json` (0600, git-excluded) — so `talaria-app eval --gateway`, which sends it on the workbench credential, shows on the ticket's usage. `talaria-app check`, `build` and `eval` run the host's own build recipe and load probe in the sandbox: the host never loads unmerged app code. [docs/sdk/outside-the-host.md](./sdk/outside-the-host.md); the agent's procedure is the `talaria-apps` product skill ([`scripts/skills/talaria-apps`](../scripts/skills/talaria-apps/SKILL.md)).
- **The harness's own runtime, provisioned by the platform.** Oh My Pi is a bun program, and the agent image ships no bun. Before `doctor`, `start_job` or `prepare_env` hands the harness out, Talaria makes sure mise is on the agent's volume (the pinned release binary, checked against its SHA-256: `MISE_VERSION`), installs the bun the harness channel verified (`talaria_workbench_harnesses::HARNESS_BUN` until one is), and, once Oh My Pi started on it, pins it globally and links `bun` into `/opt/data/.local/bin`, a directory the container's own `PATH` carries. That is not the PATH the agent's terminal has: Hermes runs each terminal command from a login-shell snapshot (with `HOME=/opt/data/home`), and Debian's `/etc/profile` resets a non-root PATH to `/usr/local/bin:/usr/bin:/bin`. So the boot hook also links `/usr/local/bin/bun` to it, on every start. It is idempotent and needs no download once done; `doctor` reports it as `runtime` and probes the harness from that same login shell, as the agent's terminal would run it.
- **A shared Rust compile cache.** For any repo with a `Cargo.toml`, sccache becomes cargo's compiler wrapper, with one cache per department at `/opt/data/workbench/harness/sccache` (20 GiB cap). Every job still starts from an empty `target/`, but a dependency any job already compiled comes out of the cache instead of being rebuilt, so only the first job after a dependency change pays for the full graph. It's scoped to the repo through `mise.local.toml`'s `[env]`, never set globally. Opt out with `sccache = false` in `.talaria/workbench.toml`.

```toml
# .talaria/workbench.toml (optional)
apt = ["libssl-dev", "protobuf-compiler"]
sccache = false   # opt a Rust repo out of the shared compile cache

[tools]           # extra mise tools, merged over detection
protoc = "28"
```

It is idempotent and cheap once versions are cached, so agents call it on every job. A missing tool is fixed by declaring it in the repo, never by the agent installing it. Talaria's own `mise.toml` is the example: the same file gives people and agents Rust, Bun, Node, and mold.

## Keeping a job's disk bounded

Job teardown answers *"is this job over?"* — `finish_job` stops the builds, abandoning removes the workdir, and the sweep catches whatever never called a verb. What nothing asked was *"how big is this?"* A job that is perfectly alive — `started`, ticket open, agent working — holds a checkout plus whatever that project's toolchain writes beside it, and a cold Rust `target/` is 4–20 GiB on its own. Ten live jobs in a department is 200 GiB of entirely legitimate work, and the first notice is a build that fails on ENOSPC.

Two things have to be true to fix that for **any** project, not just the ones Talaria happens to know. Somebody has to measure, because growth nothing reports is growth nobody sees until it is an outage. And somebody has to know what is *rebuildable* — the platform cannot guess that `target/` costs a cargo build while `.venv` cost twenty minutes and a private index. Only the project knows that.

### The third rung: reclaim

| | Processes | Build artifacts | Checkout | When |
|---|---|---|---|---|
| **Stop** | killed | kept | kept | `finish_job` — the PR is open, a revise bounce still needs the tree |
| **Reclaim** | untouched | **dropped** | kept | an idle job, or the volume over budget |
| **Remove** | killed | dropped | dropped | abandoned, or the ticket closed |

**Reclaim** deletes only what the project has said it can rebuild. The checkout, the branch, uncommitted edits and `.git` all survive, so a job that is reclaimed and then resumed pays a rebuild and nothing else — and with the department's shared sccache behind it, a Rust rebuild is mostly cache hits rather than a cold graph.

### What a project declares

`.talaria/workbench.toml` is already where a repo tells the workbench about itself, so cleanup joins it rather than earning a second file:

```toml
[cleanup]
# Rebuildable. Dropped from an idle job before its checkout is ever touched.
# These MERGE OVER detection — name what detection would miss.
artifacts = ["target", "dist", ".turbo"]

# Expensive to recreate: a private-index virtualenv, a downloaded model, a
# fixture corpus. Never dropped, whatever detection thinks, whatever the
# pressure. `keep` always wins over `artifacts`.
keep = [".venv", "fixtures/corpus"]

# This repo's ceiling for ONE job's workdir. The platform default applies
# when unset. A job over its ceiling is reclaimed at the next idle check
# rather than waiting for the volume to get tight.
maxWorkdirGib = 40
```

Every path is **repo-relative**. An absolute path, a `..` segment, an empty segment, or `.git` at any depth is refused and reported back through `doctor` — this list ends in an `rm -rf` inside a container, so it gets the same discipline as `job_workdir`: validated in Rust, validated again in the script, and never handed to a shell on trust.

### What a project gets for free

A repo that declares nothing still gets sane behavior, from the same marker scan `prepare_env` already runs:

| Detected | Treated as rebuildable |
|---|---|
| `Cargo.toml` | `target` |
| `package.json` | `node_modules/.cache`, `dist`, `build`, `.next`, `.nuxt`, `.svelte-kit`, `.turbo` |
| `pyproject.toml`, `requirements.txt`, `.python-version` | `__pycache__`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache` |
| `pom.xml` | `target` |
| `build.gradle`, `build.gradle.kts` | `build`, `.gradle` |
| `*.sln`, `*.csproj` | `bin`, `obj` |
| `mix.exs` | `_build` |

What is **absent** matters as much as what is there. `node_modules` itself is rebuildable only by going back to the network, so only its cache is dropped. `vendor/` is often committed and load-bearing offline. A Go build cache lives in `GOCACHE` outside the repo, so it is capped as a department cache instead of reclaimed per job. The rule throughout: *cheap and local* is reclaimable, *slow or remote* is not.

Opting out is one line — `artifacts = []` — and `keep` overrides any single detected entry, and the subtree beneath it, without discarding the rest. Detection is on by default because a project that must opt in mostly will not, and then the disk fills anyway.

### When reclaim fires

Never against a job that might be building. There is no idle *timer* to tune and get wrong: the reclaim script checks `/proc` for a live process whose cwd is inside the workdir — the same predicate `Stop` already uses, inverted — and answers `BUSY` without touching anything. A job compiling at that moment is simply asked again on the next sweep.

The existing ten-minute job sweep now runs two passes. The **status pass** is the old one, asking *"is this job over?"*. The **size pass** asks what it never could:

- **Per-job ceiling.** Every job still holding a workdir (`started`, `awaiting_approval`, `pr_open`, `superseded`) is measured. One over its ceiling — its repo's `maxWorkdirGib`, or the platform's 25 GiB default — is reclaimed, because a single job is not entitled to the whole disk.
- **Volume budget.** Once the filesystem holding the workbench volume is **80%** full, any live job with something to give back is reclaimed, oldest first, whatever its ceiling. This is the backstop for the case the per-job rule cannot help with: several genuinely active jobs, none individually outrageous, that together fill the disk.

Oldest-first matters: the job most likely to be picked up again keeps its cache longest.

Everything in the size pass is best-effort and per job. A container it cannot reach, a workdir with no checkout, a repo with no policy, or a busy build is skipped — never retried in a tight loop, and never allowed to fail the sweep. The platform does not guess on a repo it could not read.

Every reclaim is logged with the job, the paths dropped and the bytes recovered, and the sweep's own summary line carries the total. Putting it on the ticket's activity alongside the other job transitions — where the audit spine already lives, and where a deletion belongs — is not wired yet.

## Work sessions

Dispatch is not a single exchange. When a ticket enters an agent-start column with an agent assigned, Talaria pushes the work and then **keeps the session going** — continuation turns carrying live ticket status, up to 12 turns with 10 minutes of listening each — until the ticket reaches review/blocked/done. Agents work like a developer at a desk: run the harness, read its structured result, steer, test, repeat. UI work is verified **in a real browser** with screenshot evidence — the agent's own Hermes browser tool, which runs in its sandbox and reaches a dev server on localhost (on v0.22.4 that is `browser_exec`, the Browser Use CLI Hermes enables by default in place of the `browser_*` tools, and its `capture_screenshot()` keeps a PNG whether or not the model can see images); Playwright is for a repo's own e2e suite — "a UI change without a browser check is unverified" (see the `workbench-driving` canonical skill).

Behind the session sit the quality gates: plans (and the heavy-effort approval), the **QA judge** (enforcing by default when enabled — revise verdicts bounce the ticket straight back to the agent with the issues, capped at 3 revisions before a human takes over; pass/escalate always reach a human), and human sign-off as the only path to done.

The chat boundary is policy, not habit: agents never write, modify, or commit code from a chat thread, no exceptions for small changes. Dev work requires a ticket and a workbench job — a dev-work request in chat is answered by creating or linking the ticket and moving execution into the workbench, even when a human explicitly asks for an out-of-band change, and dev-work instructions given in chat are captured as comments on the relevant ticket. The rule ships in every rendered soul (the dev-policy header) and in the fleet-wide talaria-toolkit skill.

### Concurrency and queueing

A workbench agent shares **one** container on **this VM**. Conversation-only agents stay cheap and uncapped. Coding work packs against the VM's `MemAvailable`:

- **VM keep-back** — 25% of `MemTotal`, clamped 2–16 GiB (`TALARIA_HOST_RESERVE` overrides). Kernel, docker, Postgres, Redis, and the app keep that RAM. Agents are `oom_score_adj: 500` so the kernel kills them first.
- **Push / pull** — a session or `start_job` is offered when free RAM can take the next job after that keep-back. Otherwise the ticket is **queued** (`work_wait`): the board card and ticket ticker say "queued · N ahead" / "next up — waiting for RAM" with the packing reason; the 60s sweep still starts it when a slot frees. Approving a heavy plan against a full VM toasts the same reason. Runaway guard is 16 jobs, not a desk size.
- **Ceiling** — each workbench container's hard `mem_limit` is `MemTotal − keep-back` (and never above 32 GiB). A leak OOMs **that agent**, not the VM. Reservation grows with live jobs; the ceiling does not shrink to the estimate.
- **CPU** — every live job's build runs in that one container, so its CPU is the render's, not the chassis's. `cpus` is the host's cores less an eighth kept back for the platform, at least 2 (32 cores → 28): a ceiling so cargo, Go and the JVM, which size their parallelism from the cgroup's limit, do not each assume the whole host, and never the two cores an older chassis's `cpus: ${AGENT_CPUS:-2}` gave (on 2026-11-04 that held three tickets' builds to two cores of a 32-core host, and a cold build ran past Hermes' 420 s tool ceiling). `cpu_shares` is 512, half the default, so sixteen builds yield to the app and Postgres under contention. Operators override both in `fleet/.env`: `AGENT_WB_CPUS` (0 = no limit) and `AGENT_WB_CPU_SHARES`. A chassis `AGENT_CPUS` does not reach a developer agent. Hermes takes `MAX_LIVE_JOBS_PER_AGENT + 8` concurrent turns (`gateway.api_server.max_concurrent_runs`, Hermes' default 10 counts chats and crons too). All of these are read when the container is created: an existing agent gets a change on its next **roll** (Agents → the agent → Roll, or Roll all).
- **Observability** — once-a-minute `docker stats` plus host pressure (`ok` / `tight` / `critical`) and a leak flag (RSS climbing ≥256 MiB/min for 8+ minutes past 2 GiB) on `GET /api/fleet/resources` and the run-detail Resources pane.

Packing floors: **conversation** 768 MiB / 2 GiB; **workbench idle** 2 GiB; **per job** 1 / 2 / 4 GiB (light / standard / heavy).

The 2026-09-17 dogfood freeze — fourteen tickets, eleven jobs, 4 GiB chassis, twenty-six OOM kills — was a hard `mem_limit` plus unbounded pile-up. Packing + a 32 GiB last-ditch ceiling replaces both the 3-job stall and the 8g one-size box.

One known amplifier stays out of packing, tracked separately: ever-growing session contexts (retried tickets can carry millions of tokens). Leftover per-job processes and workdirs are the job teardown's (above).


### Observing a run

The run-detail modal (every "watch the work" affordance opens it) is the full-insight view, one pane per question:

- **Agent** — Hermes replies and its own tool calls, retained turns above the live tail. A terminal call that invokes the coding harness is not shown here.
- **Turns** — each harness exchange: the ask the agent sent, the harness output, and the prose the agent wrote back before it did anything else.
- **Resources** — the agent container's cpu/memory/process sparklines over the run's window, sampled once a minute by the platform (admin-only; the same series feeds Observability → Compute).

What the live stream cannot show on its own: tool RESULTS for tools that execute inside the agent container (the persona's completion frames don't carry them). The **talaria-events** Hermes plugin closes that gap: rendered into every agent, it reports each tool call's name, arguments, and result (clamped, secret-scrubbed at the api boundary) to `POST /api/agents/tool-events`, which lands `toolfull` frames on the live run's watch stream — so results appear live and in the retained transcripts. Correlation is the agent's newest live work session (a documented v1 approximation; exact persona-session pinning is a follow-up).

## The harness: Oh My Pi

The workbench runs one coding harness, **Oh My Pi** (omp), defined once in `api/crates/talaria-workbench-harnesses`. It authenticates through Talaria's gateway on the workbench credential (metered and attributed) unless the agent has a coding account signed in (see above), keeps its config and sessions in `PI_CODING_AGENT_DIR` on the department state volume, reads the agent's MCP grants from a rendered `mcp.json`, and is invoked unattended (print/json mode, `--auto-approve`, no TUI) through a **launcher of the job's own**.

The workbench credential reaches omp as `TALARIA_WORKBENCH_API_KEY`, and the rendered `models.yml` names that variable as the `talaria` provider's `apiKey` (a bare name: omp reads an `apiKey` that names an env var from the env, and sends anything else as the literal key). Two things decide that shape. Hermes strips its provider names (`OPENAI_API_KEY`, `OPENAI_BASE_URL`, `ANTHROPIC_*`, … — the set is in `api/crates/talaria-agent-secrets/src/hermes_stripped_env.txt`) from every command its terminal runs, and `terminal.env_passthrough` cannot put them back; the key used to ride `OPENAI_API_KEY`, so omp started from the agent's terminal sent no key at all. And omp reads `models.json` only once, converting it into a `models.yml` beside it that it reads from then on, so the render writes `models.yml` itself: a re-rendered model list or key name then reaches omp on its next start instead of never. Claude Code, Codex, OpenCode and Pi are not offered; their skill names are signposts pointing at Oh My Pi.

omp is installed once per department volume under `/opt/data/workbench/harness/omp/<version>`, never resolved as `@latest` on each run: omp releases almost daily and its bun floor moves with it (1.3.14 → 1.4.4 on 2026-10-28), so an unpinned harness broke whenever a release outran the sandbox's bun. Which version, and which bun it runs on, is the **workbench harness channel**'s call (docs/UPDATES.md, "The workbench harnesses"): it checks npm and bun's releases on a schedule, moves the harness's bun first when a release needs a newer one, installs a candidate beside what a workbench runs and smoke-tests it through a job's own launcher, and only then makes it what new jobs run. `OMP_VERSION` and `HARNESS_BUN` are the bootstrap fallback a job runs until a newer pair is verified on the instance. A running job keeps the install it started on until it ends. No custom image is required. The agents' built-in browser follows the same pattern: its engine (`agent-browser`, pinned by the Hermes image's own lock and driving the image's Chromium) is installed from npm onto the agent's volume before an agent with the browser and the terminal on starts, which makes the chassis's pinned external resolvers (`AGENT_DNS_1`/`_2` in `fleet/.env`) a hard dependency: no DNS, no browser, and only the app's log says so. A Developer Agent has the terminal open, so its browser is Hermes' `browser_exec`; an agent with the terminal closed gets no browser at all, because Hermes' local browser skips its private-address check on the grounds that the terminal already has that reach (docs/ARCHITECTURE.md, "The fleet"). For instant first-runs, build the **workbench image** (`scripts/build-workbench-image.sh`: Hermes chassis + the dev-env baseline — not omp, which is the pinned per-volume install; no Playwright browser, which the runtime `PLAYWRIGHT_BROWSERS_PATH` on the department volume would hide anyway) and set `TALARIA_WORKBENCH_IMAGE` in the app's env; Developer Agents render on it.

## Roadmap

The role workbenches: data (real query/notebook execution, publish-gated), design (asset pipeline + browser rendering), publishing (CMS/email with human-gated sends), web-operator (allowlisted browser work with session audit artifacts).
