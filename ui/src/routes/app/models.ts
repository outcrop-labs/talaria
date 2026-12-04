// Shared constants/helpers for the Models page (Models.svelte + its panels).
import type { AffectedAgent, DecideAffected, EndpointOpResult } from '@/lib/models'

// Every model this instance runs. The model classes come first, then the views
// across them. Language models are the providers and the models each offers:
// agents' tiers pick from these catalogs, the class (local/cloud) drives the
// cost split, and each cloud provider's dialog is where its models are priced.
export const MODEL_TABS = [
  // The page is Models, so its first tab says which kind it lists. The id is
  // the URL's and stays: /models has always been this tab. It was "Providers"
  // until the other classes joined, and search still finds it by that word
  // (lib/settings-nav.ts).
  { id: 'models', label: 'Language models' },
  // The model that answers Talaria's own typed questions, the hosts it is
  // picked from, and the census of where it is asked (/api/admin/decide).
  // `?host=<id>` opens one host, `?site=<id>` one site.
  { id: 'decision', label: 'Decision models' },
  // The models knowledge search runs on: the embedding model (shown, as the
  // embeddings container serves it) and the reranker (set here). The index
  // they feed stays on Agent policy › Knowledge search.
  { id: 'retrieval', label: 'Retrieval models' },
  // Roles also carries Talaria's own workers (Muse, Distiller, …) — the old
  // Platform tab folded in, since it answered the same question ("which model
  // runs this") over the same picker in a different layout.
  { id: 'roles', label: 'Roles' },
  // Fitness sits right after the panel that ASSIGNS a model, because it is
  // the evidence behind those assignments: an admin reads "which model runs
  // this" and then "and is it any good at it".
  { id: 'fitness', label: 'Fitness' },
  // Who may pick which model, and how much model calls may spend: the member
  // allowlist and the LLM budgets, which moved here from Data & security.
  // The id is the URL's and stays, so /models/access still opens it.
  { id: 'access', label: 'Access & limits' },
] as const
export type ModelsTab = (typeof MODEL_TABS)[number]['id']

/** One line per thing a removal would change: each agent, then the decision
 *  model and each decision host that borrows the endpoint's key — so a
 *  confirm never lists nothing. */
export const describeAffected = (affected: AffectedAgent[], decide?: DecideAffected) =>
  [
    ...affected.map((a) => `  • ${a.slug}${a.aliases.length ? ` (tiers: ${a.aliases.join(', ')})` : ''}${a.fallbacks ? ' (fallback)' : ''}`),
    ...(decide?.pick ? ['  • the decision model (decisions turn off)'] : []),
    ...(decide?.hosts ?? []).map((h) =>
      h === decide?.pickHost ? `  • decision host ${h} (loses its key; the decision model runs there)` : `  • decision host ${h} (loses its key)`,
    ),
  ].join('\n')

/** The cascading confirm's message for a 409: who still uses the endpoint, and
 *  what going ahead does to each kind — agents get new config versions, the
 *  decision port turns off, or a host loses its key (and, when the decision
 *  model runs there, decisions stop answering until it has one). */
export const cascadeMessage = (r: Pick<EndpointOpResult, 'affected' | 'decide'>) => {
  const agents = r.affected ?? []
  const steps: string[] = []
  if (agents.length > 0) {
    steps.push(
      'Remove it from those agents too? Each gets a new config version (revertible); running managed agents restart, and a stopped one picks it up when it next starts.',
    )
  }
  if (r.decide?.pick) steps.push('Decisions turn off: every site runs its own path.')
  if (r.decide?.hosts.length) steps.push('A decision host that borrows its key needs a key of its own.')
  if (r.decide?.pickHost) {
    steps.push(`Decisions stop answering until ${r.decide.pickHost} has one: every site runs its own path meanwhile.`)
  }
  return `Still used by:\n${describeAffected(agents, r.decide)}\n\n${steps.join(' ')}`
}

// The OpenRouter no-train routing default: deny data collection and restrict
// to US providers. No provider list is stored — the gateway injects the live
// US pool from OpenRouter's provider catalog on every call (llm-gateway).
export const OPENROUTER_NO_TRAIN = {
  provider: {
    data_collection: 'deny',
    allow_fallbacks: true,
  },
}
export const GENERIC_NO_TRAIN = { provider: { data_collection: 'deny' } }
