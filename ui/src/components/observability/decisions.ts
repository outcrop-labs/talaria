// The Cost tab's Decisions group (GET /api/cost `decisions`): every request
// the decision port made in the last 30 days — a site's call, a shadow
// comparison, an admin's Test — one ledger row per request, by site, host and
// model. A host that answers several questions at once makes one request; a
// chat model asked three questions makes three. They are counted in every
// spend figure on the page and against no LLM budget (talaria-gateway
// usage.rs: metered, not capped). The api names hosts and sites; this module
// only says them. Pure, so vitest's node environment loads it.
import { formatTokens, formatUsd } from '@/lib/format'

export interface DecisionLine {
  /** The site that asked (a decide site id), or `test` for an admin's Test. */
  feature: string
  featureLabel?: string
  /** The decision host's id; `providers` for a pick on Your language models. */
  host: string
  /** The host's name now; absent for a host since removed. */
  hostLabel?: string
  /** The Language-models endpoint a pick on Your language models called. */
  endpoint: string | null
  /** The host's preset. */
  provider: string
  llmModel: string | null
  endpointClass: 'local' | 'cloud' | null
  calls: number
  inputTokens: number
  outputTokens: number
  /** Null when nothing on the line is priced. */
  cost: number | null
  unpricedTokens: number
  /** The basis every priced row shares (`local`, `provider`, …), if one. */
  basis: string | null
  medianMs: number | null
}

export interface Decisions {
  calls: number
  inputTokens: number
  outputTokens: number
  /** The priced lines' dollars; null when no line is priced. */
  cost: number | null
  unpricedTokens: number
  rows: DecisionLine[]
}

/** The built-in host's id (talaria-decide `BUILTIN_HOST`). */
export const BUILTIN_HOST = 'providers'

const usd = (n: number | null) => formatUsd(n, { group: true })

/** Where a line's calls went: the host's name, the Language-models endpoint
 *  a pick on Your language models called, or a removed host by its id. */
export function decisionHostName(l: Pick<DecisionLine, 'host' | 'hostLabel' | 'endpoint'>): string {
  if (l.host === BUILTIN_HOST) return `${l.hostLabel ?? 'Your language models'} · ${l.endpoint ?? '(no endpoint)'}`
  return l.hostLabel ?? `${l.host} (removed)`
}

/** Who asked: the site's name, "Test" for an admin's Test. */
export function decisionFeatureName(l: Pick<DecisionLine, 'feature' | 'featureLabel'>): string {
  return l.featureLabel ?? (l.feature === 'test' ? 'Test' : l.feature)
}

/** A line's cost in words. A host you run is $0 and says so; nothing priced
 *  is "unpriced", never "$0"; a line partly priced says what is not. */
export function decisionCostLabel(l: Pick<DecisionLine, 'cost' | 'unpricedTokens' | 'basis'>): string {
  if (l.cost === null) return 'unpriced'
  const dollars = l.basis === 'local' ? '$0, your hardware' : usd(l.cost)
  return l.unpricedTokens > 0 ? `${dollars} + ${formatTokens(l.unpricedTokens)} tokens unpriced` : dollars
}

/** Why a line is unpriced, for its title: a decision host takes no price of
 *  anyone's, and a Language-models endpoint is priced on its provider. */
export function decisionUnpricedWhy(l: Pick<DecisionLine, 'host' | 'unpricedTokens'>): string | undefined {
  if (l.unpricedTokens === 0) return undefined
  return l.host === BUILTIN_HOST
    ? 'Priced on its provider, in Models › Language models, like any of its calls.'
    : "This host's replies carried no charge, and no price can be set for a decision host's model."
}

/** The group in one line, under its title. Its dollars are worded as a
 *  line's are: nothing priced is "unpriced", never "$0", and only the priced
 *  part is said to be in the spend above — unpriced tokens are in no dollar
 *  figure on the page. */
export function decisionsSummary(d: Pick<Decisions, 'calls' | 'inputTokens' | 'outputTokens' | 'cost' | 'unpricedTokens'>): string {
  const calls = `${d.calls.toLocaleString('en-US')} ${d.calls === 1 ? 'request' : 'requests'}`
  const tokens = `${formatTokens(d.inputTokens + d.outputTokens)} tokens`
  if (d.cost === null) {
    return `${calls} and ${tokens} in the last 30 days, all unpriced, so none of it is in the spend above. No LLM budget counts them.`
  }
  if (d.unpricedTokens > 0) {
    return `${calls}, ${tokens}, ${usd(d.cost)} + ${formatTokens(d.unpricedTokens)} tokens unpriced in the last 30 days. The ${usd(d.cost)} is counted in the spend above; no LLM budget counts any of it.`
  }
  return `${calls}, ${tokens} and ${usd(d.cost)} in the last 30 days, counted in the spend above and against no LLM budget.`
}

/** The lines, most tokens first, then most calls — the api's own order,
 *  kept for a reader that re-sorts. */
export function decisionLines(d: Decisions | undefined): DecisionLine[] {
  return [...(d?.rows ?? [])].sort((a, b) => b.inputTokens + b.outputTokens - (a.inputTokens + a.outputTokens) || b.calls - a.calls)
}
