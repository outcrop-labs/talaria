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
  live catalog. When the catalog cannot be read, the dialog quotes the provider's own words; a
  web page answered in place of an API error is named as one, with its title.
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
| **decision host** | Calls a decision host made (see [What decision calls cost](#what-decision-calls-cost)). Only the charge on the host's own reply prices them, and this host's replies carried none. The row names the host and offers no fix: no price can be set for a decision host's model, and the **Unpriced cloud usage** alert leaves these tokens out |

Each unpriced model, except a decision host's, offers three fixes:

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

**Dollar budgets count all of this,** except decision calls, which no budget counts. Budgets read
the same prices, so a price that appears, from the catalog or from you, also counts toward every
USD ceiling whose window holds those calls.
After upgrading from a release that left OpenRouter agent turns at $0, that history re-prices at
once, and an agent already over its ceiling is refused on its next call. Check the ceilings under
**Models → Access & limits → LLM budgets** when you upgrade.
- **Remove provider** — cascades: every agent on it gets new versions and a re-render, and each
  running one restarts onto them (offline for about a minute). An agent someone stopped stays
  stopped and picks the change up when it next starts.

## Decision models

**Decision models** (`/models/decision`) holds the decision model: the model that answers
Talaria's own typed questions (yes or no, pick one, how much) with a probability, instead of
writing prose that code has to read back. It is off until you pick one, and Talaria recommends
none. The header's **Add host** adds a place to pick one from.

### The decision model

| Row | Notes |
| :--- | :--- |
| **Decision model** | One searchable list over every host. **Off** comes first ("Every site runs its own path"); each row names its host and wire on its second line. Your language models that answered with no probability sit behind a last row, **Show N models with no confidence**: they can still be picked, and no site ever acts on their answers. A pick no catalog lists any more stays selected and says *No longer listed*. Picking applies at once |
| **What it answers** | Yes or no, pick one, how much, as far as the host's wire carries them. Each says what its last **Test** measured: answered, *no confidence* (answered without a probability), *refused* (by the host), *declined* (by the model), *no answer* (it timed out or could not be reached, which says nothing yet about what it can answer), or *untested*, which is not a no |
| **Time budget** | Past this, a site runs its own path instead of waiting. Empty means the default, 4,000 ms. A call that runs past it says "No answer within 4000 ms (the timeout)." A host that never takes the connection says it could not be reached, whatever the budget |

The status beside the picker is one of *Off*, *Not tested*, *Testing…*, *Answering*, *No
confidence*, *Refused*, *Declined*, *No answer*, *Unreadable*, *Interrupted*, *Host removed* or
*Not usable*, the last two with the reason underneath. *Refused* means the host said no; a Test
that timed out or could not reach the host reads *No answer*. When the pick runs anywhere but your own hardware,
the section says that ticket and message text is sent to that host to be judged. A host you run
counts as your hardware only at an address on your own network: the same classifier, or LM
Studio, at a public URL is filed under Cloud and gets the notice.

**Test** (the section's button, and each model's own) asks the fixed questions, one per kind of
question the host's wire answers: does a message about a duplicate charge ask for money back,
which team should take it, how upset is its writer. A host that answers several questions in
one request gets them together; a classifier gets them one at a time. The server runs the Test
and keeps the result, so reloading the page mid-Test shows *Testing…* and then the result, and a
Test cut off by a restart reads *Interrupted*. A refusal is the host's own words, word for word:
"TypeSafe refused (403): Must supply an API key! Check your request and try again." **Raw reply**
shows what came back. What a Test shows is only what the server kept: changing a host's URL,
wire, path or key forgets its Tests, and its models read *Not tested* again. A pick saved before
hosts (an `endpoint:model` on Your language models) is tested as it was saved. Each answer shows
the time of the request that answered it: a chat model is asked one question per request, so
each answer has its own; a host that answered all three in one request shows that request's time
on each, "812 ms, one request for 3 answers". A Test's requests are calls like any other: they
are recorded under **Observability → Cost → Decisions** as *Test*.

### Hosts

Hosts are grouped like providers: **Self-hosted**, **Cloud** (by the preset, or by the URL you
gave for one that takes a URL), and **From Language models**, which holds **Your language
models**: every model chosen on a provider on Language models, asked through chat and scored
from its logprobs, each with its provider's own key.

Each host's row shows how many decision models its catalog lists (or *Catalog not read yet*),
its address when it is one of yours, *in use* when the decision model runs on it, and its key:
*Key stored*, *Key from Language models*, *Needs a key*, *No key required* or *Each provider's
key*. Its menu has **Manage**, **Add key** (when it needs one), **Refresh catalog**, and, for a
borrowed key, **Open on Language models**. `/models/decision?host=<id>` opens one host, and the
Secrets inventory links each decision host key there.

### Add a host

| Field | Notes |
| :--- | :--- |
| **Host** | The preset, in a fixed order with none preselected or recommended: Baseten, DeepInfra, Fireworks AI, OpenAI, OpenRouter, Perplexity, Requesty, TypeSafe, Vercel AI Gateway, then LM Studio, Ollama, a self-hosted classifier (TEI), vLLM, then **Custom endpoint** |
| **Name** | What it is called everywhere; it also becomes the host's id |
| **Base URL** | Only for a host you run (LM Studio and Ollama are prefilled with their usual local address) |
| **Wire** / **Path** | Custom endpoint only: which request format it speaks (System One, OpenAI Decisions, Chat or Classifier), and its route when it is not that wire's usual one (`/v1/systemone`, `/v1/decisions`, `/chat/completions`, `/predict`) |
| **API key** | Stored encrypted and never shown again. When a provider on Language models already calls this host (OpenRouter and OpenAI by their provider, others by a base URL at the same address — Vercel AI Gateway as a custom provider at `https://ai-gateway.vercel.sh/v1`), the switch **Use the key saved for *provider* on Language models** is on instead, and you choose which when several can |

Adding a host never turns decisions on. Its dialog opens straight away, with its catalog read.

A host speaks one of four request formats, named for the shape of the request and not for its
address:

| Wire | What it sends and reads | Hosts |
| :--- | :--- | :--- |
| **System One** | The ticket or message as `state`, the questions by name; the answers by name | TypeSafe, OpenRouter, Requesty, DeepInfra, Fireworks AI, Baseten, Perplexity (at `/v1/decisions`), Ollama, LM Studio, vLLM |
| **OpenAI Decisions** | The ticket or message as `input`, the questions as a list; the answers in the same order | OpenAI (`gpt-6-luna`), Vercel AI Gateway (every decision model in its catalog, Jev among them) |
| **Chat** | One question per request to a chat model, scored from its logprobs | Your language models |
| **Classifier** | One question per request to a classification head | A self-hosted classifier (TEI) |

OpenAI Decisions answers are read exactly as OpenAI and Vercel document them: neither answers a
request without a key, so no reply of theirs has been observed. Vercel's public catalog has: it
lists the models Vercel marks as decision models (`type` is `evaluation`), each with the regions
it runs in and what its providers keep or train on. OpenAI publishes no decision catalog, so its
documented model, `gpt-6-luna`, is offered, and any other id can be typed. Every request in this
format names its model, so a custom endpoint speaking it is never picked on its own: when its
catalog lists nothing, type the id under **Use another id**. A pick that names no model reads
*Not usable* — "No model is named." — and nothing is sent.

### Manage a host

The dialog lists what the host is (the wire it speaks, where requests go, where it runs, how its
catalog is read, what it answers, the page the facts come from), then:

- **Name**, **Base URL**, **Wire**, **Path** — saved when you leave the field. Moving the URL to
  another address drops a key saved for the old one.
- **API key** — **Save key** / **Replace key** and **Remove key**, or, for a borrowed key, which
  provider it comes from and **Stop borrowing**. A key carried over from before each host kept
  its own says so: replace it if it is not this host's.
- **Models** — what the host's catalog lists as decision models, each with what the catalog
  states about it (its region, *Zero data retention* or *No prompt training* where the catalog
  says so — "on some providers" when it says some — and its release date) and **Use** and
  **Test**. A catalog's no is not shown.
  A catalog whose reader was written from the host's documentation rather than a reply it sent
  is marked *Docs-sourced*. A catalog that marks no model as a decision model is listed whole,
  and says so. A failed read shows the host's own words ("The catalog is unavailable: …"), and a
  host that publishes no catalog shows its documented list. **Use another id** uses or tests any
  id: hosts serve more than their catalogs list. A classifier (TEI) names the one model it serves
  and its labels, and whether those are labels Talaria reads. A classifier takes no model id, so
  when its `/info` cannot be read the note says to pick the host itself, never to type an id.
- **Remove host** — with its key. The host the decision model runs on asks first: decisions
  turn off, and every site runs its own path.

Removing a provider on Language models that the decision model runs on, or whose key a decision
host borrows, says so in its confirm.

### Where it decides

Every place Talaria can ask the decision model, each with its own switch, threshold and what its
own traffic measured. A decision that is off keeps its existing code while the model is asked
the same question with nobody listening, so you can turn one on when its agreement says so.
**Details** opens a decision with its recent cases, and `/models/decision?site=<id>` links
straight to one: a channel's settings link to **Unprompted agent replies** this way, and
Guardrails' judged checks to **Semantic guardrails**. Two decisions are switched where they act
instead: Semantic guardrails by those checks' own switches on **Agent policy → Oversight →
Guardrails**, and retrieval reranking by setting the reranker's **Provider** to *The configured
decision model* on **Retrieval models**.

The decision model used to lead **Agent policy → Oversight** (`/admin/agents`), which says where
it went for one release.

### What decision calls cost

Every request the decision model is sent is recorded in the token ledger and shown under
**Observability → Cost → Decisions**, by the decision that asked (or *Test*), the host and the
model: a decision acting, one measuring with nobody listening, and a Test alike. A host that
answers several questions at once is sent one request for them all, and that is one count; a
chat model asked three questions is sent three. Nothing of what was judged is recorded, only who
asked, where, the usage the reply reported, its charge and its time.

A decision call is priced like any call: $0 on a host you run, the charge the host puts on its
own reply (OpenRouter and Vercel AI Gateway put one on every decision), and, for a model on
**Your language models**, that provider's prices and yours exactly as for its chat calls: the
call is recorded under the model id it sent, as a chat call is, so a price you set on that id
applies even when the reply names a dated version of it. A decision host whose replies carry no charge stays unpriced, and no
price can be set for it.

A host you run means LM Studio wherever it is, since it never bills a token, or any other host
at an address on your own network. That is its price, not where the text goes: LM Studio at a
public URL is still filed under Cloud on the tab, with the notice that text leaves your instance.

**No LLM budget counts decision calls,** and none refuses one: they are recorded, not capped.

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
limit counts every token. Every limit is off until you set it. Each box saves when you leave it.
Decision calls are recorded under **Observability → Cost** as Decisions and are not counted
against these budgets, as the section says ([What decision calls cost](#what-decision-calls-cost)).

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
