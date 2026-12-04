# Admin: Models

The Models page is where the org's model stack lives: providers you add and what their models
cost, the decision model Talaria's own judgments can run on, the models knowledge search runs on,
which model runs which job, whether each model is actually good at that job, what members may
pick on their own, and how much model calls may spend. Six tabs — **Language models · Decision
models · Retrieval models · Roles · Fitness · Access & limits** — and the header's **Add
provider** on Language models is where everything starts. Language models was called
**Providers**; settings search still finds it by that name, and finds pricing there too.

Open: **Manage → Models**. Admins only.

## Add a provider

**Add provider** → pick from the list, then:

| Field | Notes |
| :--- | :--- |
| **Provider** | The preset (OpenAI, Anthropic, OpenRouter, Ollama, vLLM…) — sets the defaults |
| **Name** | What it's called everywhere in Talaria |
| **Base URL** | LAN and loopback hosts count as **self-hosted** in the cost split |
| **API key** | Stored encrypted at rest (AES-256-GCM) — never written to a config file, never shown again |
| **Advanced: env-var fallback** | Optional env-var name to read the key from, if none is stored |

Each provider card shows its class — `self-hosted` or `cloud` — model count, and base URL.
Self-hosted hardware and cloud keys sit in separate sections. A provider with models that were
used in the last 30 days and have no price says how many, as **N unpriced**.

## Manage a provider

**Manage** on the card. The key section says `● encrypted key stored` or
`none stored, using $ENV`; paste a new key to rotate. Then:

- **Available models** — trim the list to what you actually carry; add from the provider's
  live catalog.
- **Reasoning effort** — declare the levels each model accepts; they're sent verbatim.
- **Pricing** — cloud providers. One row per model, saying what its calls are priced by now:
  *Included*, *Published* (the rate and its source), *Manual*, *Close match*, or why it has no
  price. Each row has the **Included in a plan** switch and the fixes below. Published rates come
  from the provider and are read-only; **Every published price** lists them all, with
  OpenRouter's per-endpoint prices. A model the provider no longer lists still has a row while
  usage or a setting is booked under the provider's name. A provider switched from Cloud to
  Self-hosted keeps a Pricing section while calls it served as Cloud, or a setting, are under its
  name: those calls keep the class they were booked with, so they still need a price. Its own
  models are $0 and get no rows, and no lookup can be retried there.

### When usage has no price

Pricing is set on the provider, in its dialog. **Observability → Cost** lists, for admins,
every cloud model whose last 30 days of usage has no price, and each row opens its provider's
dialog at that model (`/models?endpoint=<provider name>&model=<id>`). The **Unpriced cloud
usage** alert opens **Language models**, where each provider with unpriced models says how many.
`/models?provider=<id>` opens one provider's dialog. Each unpriced model shows its tokens, and
why it has no price:

| Reason | What it means |
| :--- | :--- |
| **no published price** | The price check asked OpenRouter's public catalog and found no entry for the id, or for the shapes it also tried: the id with a snapshot date, a `:tag` or `-latest` removed, and the last segment of a path id such as `accounts/fireworks/models/<id>`. The row also says when a shape was found but withheld: a snapshot whose listed siblings are priced differently from its alias, or an OpenRouter `:online` / `:nitro` id with no entry of its own |
| **variable price** | The catalog lists the model with a variable price (OpenRouter's routers, such as `openrouter/auto`), so there is no per-token rate. Calls that carry OpenRouter's own charge are still priced |
| **suggested price** | Another host's model matched an OpenRouter entry only by its last path segment. OpenRouter's rate is offered (**Use … rate**), never applied, because that host may bill differently |
| **source didn't answer** | The catalog could not be read. The row quotes the error it gave |
| **not looked up yet** | The check runs every 6 hours and soon after new usage |
| **endpoint removed** / **no endpoint recorded** | The usage was booked under an endpoint that no longer exists, or under none, so no endpoint's published price applies |

Each unpriced model offers three fixes:

- **Set price** — dollars per 1M input and output tokens, plus cache write and cache read if you
  know them. Without cache rates, cache tokens bill at the input rate × 1.25 and × 0.1.
- **Included in a plan** — for a flat-rate plan, such as a coding plan or a subscription, or a free
  tier. Calls are priced at $0 and labelled *included*, never shown as a silent zero. This applies
  even where a published pay-as-you-go price exists, because a catalog cannot know your account is
  on a plan.
- **Retry lookup** — run the price check for that model now.

A fix re-prices that model's past calls straight away, so the spend figures and the **Unpriced
cloud usage** alert update for history as well as new usage. The order is fixed:

1. The provider's own charge.
2. *Included in a plan*.
3. A published price found by the model's own id.
4. Your manual rate. It applies only until a published price for the model's own id appears, and
   the model's row says when one has taken over. **Remove the manual rate** undoes it; switching
   **Included in a plan** off undoes that.
5. A published price found by a fuzzy match (a stripped date or tag, or a path's last segment).
   The model's row says *Close match* with the entry it was priced as, and the cost page's legend
   says "priced as … (fuzzy match)". Set a manual rate to override one: the row then says
   *Manual* and names the close match it is used instead of.

Usage booked under a provider that is gone — removed or renamed — or under none can still be
priced. **Removed providers**, under the provider lists on Language models, shows each such name
while its calls are in the 30-day window; open one to price its models by hand. No lookup can
be retried there: there is no provider left to ask.

A manual rate of $0 in and $0 out is refused: say *Included in a plan* instead, so a free model
never reads as a silent zero. The 30-day spend tile also says how much of its total is estimated
from published prices rather than charged by the provider.

**Dollar budgets count all of this.** Budgets read the same prices, so a price that appears, from
the catalog or from you, also counts toward every USD ceiling whose window holds those calls.
After upgrading from a release that left OpenRouter agent turns at $0, that history re-prices at
once, and an agent already over its ceiling is refused on its next call. Check the ceilings under
**Models → Access & limits → LLM budgets** when you upgrade.
- **Remove provider** — cascades: every agent on it gets new versions and a re-render, and each
  running one restarts onto them (offline for about a minute). An agent someone stopped stays
  stopped and picks the change up when it next starts.

## Decision models

**Decision models** holds the decision model: the model that answers Talaria's own typed
questions — yes or no, pick one, how much — with a probability, instead of writing prose that
code has to read back. It is off until you choose one, and Talaria recommends none.

- **Decision model** — the provider (a hosted decision API, a classifier on your own hardware, a
  model you already added on Language models, or an endpoint of your own), its key, its model and
  its timeout. Changes apply at once; the key has its own **Save key**. **Test** asks it one
  question and says how fast it answered and whether the answer carried a real confidence. The
  facts under it say which question shapes it answers, whether it takes several per request, and
  where its confidence comes from. When it runs outside your hardware, the page says that ticket
  and message text leaves your instance.
- **Where it decides** — every place Talaria can ask it, each with its own switch, threshold and
  what its own traffic measured. A decision that is off keeps its existing code while the model is
  asked the same question with nobody listening, so you can turn one on when its agreement says
  so. **Details** opens a decision with its recent cases, and
  `/models/decision?site=<id>` links straight to one: a channel's settings link to
  **Unprompted agent replies** this way, and Guardrails' judged checks to **Semantic
  guardrails**. Two decisions are switched where they act instead: Semantic guardrails by those
  checks' own switches on **Agent policy → Oversight → Guardrails**, and retrieval reranking by
  setting the reranker's **Provider** to *The configured decision model* on **Retrieval models**.

The decision model used to lead **Agent policy → Oversight** (`/admin/agents`), which says where
it went for one release.

## Retrieval models

**Retrieval models** (`/models/retrieval`) holds the two models knowledge search runs on. The
collections, the index's health, the backfill and the rebuild stay on **Agent policy → Knowledge
search**.

- **Embedding model** — turns text into the vectors search compares. It is shown, not set: the
  row reads what the embeddings service says it serves, its model id and how many dimensions its
  vectors have. When the service does not answer, the row says so and quotes the error it gave,
  word for word. To change the model, set `TALARIA_EMBED_MODEL`, restart the embeddings
  container, then rebuild the index on Knowledge search. Reading this tab asks only the
  embeddings service, never the vector store, so it loads while the vector store is down.
- **Reranker** — a second pass that rescores search results so the best sources come first. Pick
  the provider (Off keeps plain vector order), its endpoint URL for a self-hosted one, its API
  key (stored encrypted, never shown again) and its model. Changes apply at once; the key has its
  own **Save key**. *The configured decision model* hands the reordering to the model on
  **Decision models**.

The reranker used to be set on **Agent policy → Knowledge search** (`/admin/retrieval`), which,
for one release, says where it went and what it is set to. The Secrets inventory's reranker key
row links here.

## Roles: which model runs what

The **Roles** tab assigns a model to every job in the org. Pick a slot, pick a model; empty
slots run `auto`. Unfit assignments surface as warnings — they report, never block.

| Area | Slots |
| :--- | :--- |
| **Research** | Recon · Brief · Expedition |
| **Workbench** | Code-light · Code-standard · Code-heavy |
| **Chores** | Utility — plus the platform workers: blurb-writer, titler, summarizer, librarian |
| **Writing** | Muse · Distiller · Concluder · Briefer |
| **Judging** | The QA judge · the ticket gate, which decides whether a message on a ticket is the assigned agent's business (the decision model can also answer this, under **Decision models → Where it decides**) |
| **Agents' eyes** | Vision — reads images for every agent whose own model is not known to see; leave it empty and those agents cannot read an image |
| **Reserved** | Image-generation |
| Your assistant | Fixed — each person's assistant, set from their own settings |

The judge model is picked here, under **Judging**, and only here. **Agent policy → Oversight →
Quality review** shows which model it is and links to it (`/models/roles?job=judging` opens
Judging); switching Quality review on or off never changes the pick. Embeddings and the reranker
are not roles: they are on **Retrieval models**.

**How an agent sees.** Talaria knows a model can read images when a fitness run's vision probe
passed, the provider's catalog lists image input, or you declared it. An agent whose main model
is known to see gets images as pixels. Any other agent gets them through the Vision model, which
describes each attached image and also reads the images tools hand back. Saving the Vision slot
re-renders every agent. A new capability fact reaches agents the next time the fleet renders (any
agent edit, **Roll**, or deploy). An agent has one image mode: if its main model sees but one of its
tiers or fallbacks does not, a turn on that tier or fallback cannot read an attached image.

## Fitness: test before you trust

The **Fitness** tab measures whether a model holds a slot, and what holding it costs.
Grey means nothing has measured it — **which is not a pass**. **Test a model**: pick a
candidate and the tiers to probe — the capability bands fitness sorts models into, a
different sense of "tier" than an agent's model aliases — and the footer shows the bill
before you start: *Start: 42 calls, $0.31*. The run charges your provider; the long tier
can be stopped at any case boundary and resumes where it left off. The cost figure is a
floor, not a total.

## Access & limits: what members may pick, and what calls may spend

**Member access** limits which models non-admins may pick for AI drafting and as their
preferred model. Keep the expensive ones for deliberate, admin-configured use — agents' own
brains are set per agent and unaffected.

**LLM budgets** are rolling-window ceilings the gateway checks before every model call:

| Row | Notes |
| :--- | :--- |
| **Spending window** | How many hours of spend each limit counts (24 by default) |
| **Whole organization** | Tokens, dollars, or both, across every caller; empty means no limit |
| **Each agent or key** | The same limits, counted for one agent, API key, app (`app:<slug>`) or built-in feature at a time |

A call is refused with `429 budget_exceeded` once the spend recorded in the window reaches a
limit, and calls resume as older spend ages out. The refusal names this tab. A dollar limit
ignores calls nothing prices (see [When usage has no price](#when-usage-has-no-price)); a token
limit counts everything. Every limit is off until you set it. Each box saves when you leave it.

LLM budgets were set on **Data & security → Security** (the *Limits* section) through v0.15.1;
for one release, that tab says where they went and what they are set to.

## API keys for other tools

Members granted **Mint API keys** can mint personal LLM-gateway keys in
**Settings → API keys** — an OpenAI-compatible base URL and model list drawn from this page —
for external tools. Keys are scoped to the models allowed here.

Each key carries its own ceilings (**Limits…** on the row): a spend cap in tokens and/or
dollars over the org budget window, and a requests-per-minute throttle. They are the owner's
to set — a leaked or runaway key then burns only what its owner decided it may. A personal cap
can only tighten, never raise past, an admin's ceiling; hitting it answers `429 budget_exceeded`
(or `rate_limit_exceeded`) with `retry-after`, which standard OpenAI clients honor. A budget
refusal also says when the window's spend falls back under the cap, if nothing more is spent:
`error.resets_at` (epoch seconds) and the same time in its message.
