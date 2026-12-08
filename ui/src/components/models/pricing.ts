// Model pricing: how each provider's models are priced, and an admin's three
// fixes for one nothing prices (GET /api/cost/unpriced, PUT/DELETE
// /api/cost/prices, POST /api/cost/unpriced/lookup — all admin). The fixes
// are made on the provider, in its dialog on Models › Language models.
// Observability › Cost lists what is still unpriced, and each row links to
// the provider. The decisions — the price precedence and each model's reason —
// are the api's; this module only names them, shapes the request bodies, and
// says what a save did.
import { createQuery } from '@tanstack/svelte-query'
import type { ChipTone } from '@/components/ui/chip'
import { delJson, getJson, postJson, putJson } from '@/lib/fetch-json'
import type { LlmEndpoint } from '@/lib/fleet-defs'
import { formatTokens, formatUsd } from '@/lib/format'
import { resolve, type MaybeGetter } from '@/lib/reactive-arg'

/** The anchor of the Cost tab's list of unpriced models. The "Unpriced cloud
 *  usage" alert linked here until pricing moved to Models, and those links
 *  stay in alert history and old docs, so the list keeps the anchor. */
export const UNPRICED_ANCHOR = 'unpriced'

export const REASON_CODES = [
  'no_match',
  'variable_price',
  'suggested',
  'source_failed',
  'not_checked',
  'stale',
  'endpoint_gone',
  'no_endpoint',
  'no_model',
  'decision_host',
] as const
export type ReasonCode = (typeof REASON_CODES)[number]

/** A short chip label and tint per reason. A source that failed is a real
 *  failure (danger); a catalog miss or a stale price is attention (warn);
 *  the rest are facts about the ledger, not faults (neutral). */
export const REASON_META: Record<ReasonCode, { label: string; tone: ChipTone }> = {
  no_match: { label: 'no published price', tone: 'warn' },
  variable_price: { label: 'variable price', tone: 'warn' },
  suggested: { label: 'suggested price', tone: 'accent' },
  source_failed: { label: "source didn't answer", tone: 'danger' },
  not_checked: { label: 'not looked up yet', tone: 'neutral' },
  stale: { label: 'price no longer applies', tone: 'warn' },
  endpoint_gone: { label: 'endpoint removed', tone: 'neutral' },
  no_endpoint: { label: 'no endpoint recorded', tone: 'neutral' },
  no_model: { label: 'no model recorded', tone: 'neutral' },
  decision_host: { label: 'decision host', tone: 'neutral' },
}

export const reasonMeta = (code: string): { label: string; tone: ChipTone } =>
  (REASON_META as Record<string, { label: string; tone: ChipTone }>)[code] ?? { label: code, tone: 'neutral' }

export interface UnpricedReason {
  code: string
  text: string
  checkedAt?: string
}

export interface UnpricedModel {
  /** The ledger's endpoint text; '' when the rows carry none. */
  endpoint: string
  endpointExists: boolean
  provider: string | null
  model: string
  generations: number
  promptTokens: number
  completionTokens: number
  cacheWriteTokens: number
  cacheReadTokens: number
  tokens: number
  firstSeen: string | null
  lastSeen: string | null
  reason: UnpricedReason
  /** OpenRouter's entry for a model another host serves under the same
   *  last path segment — offered, never applied. */
  suggestion?: Suggestion
  /** Set when an added decision host booked these calls (`decide:<host id>`):
   *  only the charge on the host's own reply prices them, so the row offers
   *  no fix. `decisionHostLabel` is its name now, absent once removed. */
  decisionHost?: string
  decisionHostLabel?: string
}

export interface Suggestion {
  matchedId: string
  in: number
  out: number
  cacheWrite: number | null
  cacheRead: number | null
}

/** A model priced by a FUZZY catalog match (a stripped tag, date or path
 *  segment found the entry) — an admin's manual rate overrides it. */
export interface FuzzyPriced {
  endpoint: string
  model: string
  matchedId: string
  matchKind: string
  generations: number
  tokens: number
  cost: number
}

export type PriceMode = 'manual' | 'included'

export interface PriceSetting {
  endpoint: string
  model: string
  mode: PriceMode
  in: number | null
  out: number | null
  cacheWrite: number | null
  cacheRead: number | null
  note: string | null
  setBy: string | null
  updatedAt: string | null
  rowsPriced: number
  tokensPriced: number
  /** Has usage, prices none of it: the provider's charge or a published
   *  price got there first. */
  shadowed: boolean
}

export interface Repriced {
  rows: number
  pricedRows: number
  unpricedRows: number
  tokens: number
  cost: number
  basis: string | null
}

export interface UnpricedOverview {
  unpriced: UnpricedModel[]
  prices: PriceSetting[]
  /** Absent from an api that predates it. */
  fuzzy?: FuzzyPriced[]
}

export function useUnpriced(enabled: MaybeGetter<boolean>) {
  return createQuery(() => ({
    queryKey: ['cost-unpriced'],
    queryFn: () => getJson<UnpricedOverview>('/api/cost/unpriced'),
    enabled: resolve(enabled),
    refetchInterval: 60_000,
  }))
}

/** Every query a pricing change moves: this list, the ledger totals, the
 *  alert that counts unpriced tokens, and the registry, which lists each
 *  provider's own pricing. */
export const PRICING_QUERY_KEYS = [['cost-unpriced'], ['cost'], ['alerts'], ['fleet-endpoints']] as const

/** What the panel calls the endpoint a row was booked under. */
export const endpointLabel = (endpoint: string): string => (endpoint === '' ? '(no endpoint)' : endpoint)

/** Rows booked without a model id can be priced by nothing — they age out of
 *  the window — and neither can a decision host's, which only the charge on
 *  its own reply prices: neither offers a fix (the api would refuse both). */
export const canFix = (m: Pick<UnpricedModel, 'model' | 'decisionHost'>): boolean => m.model !== '' && !m.decisionHost

/** What the unpriced list calls the source of a row: the provider's name, or
 *  a decision host's, said as one. */
export const unpricedSource = (m: Pick<UnpricedModel, 'endpoint' | 'decisionHost' | 'decisionHostLabel'>): string =>
  m.decisionHost ? `${m.decisionHostLabel ?? m.decisionHost} (decision host)` : endpointLabel(m.endpoint)

/** "priced as openai/gpt-4o (fuzzy match)". */
export const pricedAsLabel = (matchedId: string): string => `priced as ${matchedId} (fuzzy match)`

/** The manual-price body that accepts a suggestion's rates as they stand. */
export const suggestionBody = (target: PriceTarget, s: Suggestion): Record<string, unknown> => ({
  endpoint: target.endpoint,
  model: target.model,
  mode: 'manual',
  priceInPerMtok: s.in,
  priceOutPerMtok: s.out,
  priceCacheWritePerMtok: s.cacheWrite,
  priceCacheReadPerMtok: s.cacheRead,
  note: `OpenRouter's rate for ${s.matchedId}, accepted as a suggestion`,
})

/** "$0.02 in · $0.076 out per 1M" for a suggestion. */
export const suggestionLabel = (s: Suggestion): string =>
  settingLabel({ mode: 'manual', in: s.in, out: s.out, cacheWrite: s.cacheWrite, cacheRead: s.cacheRead })

/** Retry asks a configured cloud endpoint; history booked under a deleted
 *  endpoint, or none, can only be priced by hand. */
export const canRetry = (m: Pick<UnpricedModel, 'endpoint' | 'endpointExists'>): boolean =>
  m.endpoint !== '' && m.endpointExists

/** "1.2M in · 40k out · 900k cache" — the cache figure only when there is one. */
export function tokensLine(m: Pick<UnpricedModel, 'promptTokens' | 'completionTokens' | 'cacheWriteTokens' | 'cacheReadTokens'>): string {
  const cache = m.cacheWriteTokens + m.cacheReadTokens
  const parts = [`${formatTokens(m.promptTokens)} in`, `${formatTokens(m.completionTokens)} out`]
  if (cache > 0) parts.push(`${formatTokens(cache)} cache`)
  return parts.join(' · ')
}

/** A rate field as typed. Blank is "not given"; anything that is not a
 *  non-negative number is an error the form names. */
export function parseRate(text: string): { ok: true; value: number | null } | { ok: false } {
  const t = text.trim()
  if (t === '') return { ok: true, value: null }
  const n = Number(t.replace(/^\$/, ''))
  return Number.isFinite(n) && n >= 0 ? { ok: true, value: n } : { ok: false }
}

export interface PriceForm {
  input: string
  output: string
  cacheWrite: string
  cacheRead: string
  note: string
}

export const emptyPriceForm = (): PriceForm => ({ input: '', output: '', cacheWrite: '', cacheRead: '', note: '' })

/** The form over a setting that exists, so changing a manual rate starts from
 *  the rate. An included setting brings only its note: it has no rates. */
export function priceFormOf(s: Pick<PriceSetting, 'mode' | 'in' | 'out' | 'cacheWrite' | 'cacheRead' | 'note'> | null): PriceForm {
  const rate = (n: number | null) => (s?.mode === 'manual' && n !== null ? String(n) : '')
  return { input: rate(s?.in ?? null), output: rate(s?.out ?? null), cacheWrite: rate(s?.cacheWrite ?? null), cacheRead: rate(s?.cacheRead ?? null), note: s?.note ?? '' }
}

export interface PriceTarget {
  endpoint: string
  model: string
}

/** The PUT body for a manual rate, or the sentence that says which field is
 *  wrong. Input and output are required; the cache rates are optional (the
 *  api bills cache tokens at the input rate × 1.25 / × 0.1 without them). */
export function manualBody(
  target: PriceTarget,
  form: PriceForm,
): { ok: true; body: Record<string, unknown> } | { ok: false; error: string } {
  const fields = [
    ['input', 'Input', form.input],
    ['output', 'Output', form.output],
    ['cacheWrite', 'Cache write', form.cacheWrite],
    ['cacheRead', 'Cache read', form.cacheRead],
  ] as const
  const values: Record<string, number | null> = {}
  for (const [key, label, text] of fields) {
    const r = parseRate(text)
    if (!r.ok) return { ok: false, error: `${label} must be a dollar amount per 1M tokens, 0 or more.` }
    values[key] = r.value
  }
  if (values.input === null || values.output === null) {
    return { ok: false, error: 'Input and output rates are both required.' }
  }
  if (values.input === 0 && values.output === 0) {
    return { ok: false, error: 'A $0 rate is “Included in a plan”. Mark the model included instead.' }
  }
  return {
    ok: true,
    body: {
      endpoint: target.endpoint,
      model: target.model,
      mode: 'manual',
      priceInPerMtok: values.input,
      priceOutPerMtok: values.output,
      priceCacheWritePerMtok: values.cacheWrite,
      priceCacheReadPerMtok: values.cacheRead,
      note: form.note.trim() || null,
    },
  }
}

/** The PUT body for "included in a plan / free" — $0, and no rates. */
export const includedBody = (target: PriceTarget, note: string): Record<string, unknown> => ({
  endpoint: target.endpoint,
  model: target.model,
  mode: 'included',
  note: note.trim() || null,
})

const rate = (n: number) => `$${Number(n.toFixed(4))}`

/** What a decision charges, in words: never a bare "$0". */
export function settingLabel(s: Pick<PriceSetting, 'mode' | 'in' | 'out' | 'cacheWrite' | 'cacheRead'>): string {
  if (s.mode === 'included') return 'Included in a plan · $0'
  const parts = [`${rate(s.in ?? 0)} in`, `${rate(s.out ?? 0)} out`]
  if (s.cacheWrite !== null) parts.push(`${rate(s.cacheWrite)} cache write`)
  if (s.cacheRead !== null) parts.push(`${rate(s.cacheRead)} cache read`)
  return `${parts.join(' · ')} per 1M`
}

/** What a save, a removal or a retry did to the window's past calls. */
export function repricedLine(r: Repriced): string {
  const calls = (n: number) => `${n} past call${n === 1 ? '' : 's'}`
  if (r.rows === 0) return 'No calls in the last 30 days to re-price.'
  if (r.unpricedRows === r.rows) return `${calls(r.rows)} still have no price.`
  const how = r.basis === 'included' ? 'included in a plan, $0' : `${formatUsd(r.cost, { group: true })}${r.basis ? ` (${r.basis})` : ''}`
  const rest = r.unpricedRows > 0 ? `; ${r.unpricedRows} still unpriced` : ''
  return `Re-priced ${calls(r.pricedRows)}: ${how}${rest}.`
}

export const setPrice = (body: Record<string, unknown>) =>
  putJson<{ price: unknown; repriced: Repriced }>('/api/cost/prices', body)

export const clearPrice = (target: PriceTarget) =>
  delJson<{ ok: true; repriced: Repriced }>('/api/cost/prices', target)

export const retryLookup = (target: PriceTarget) =>
  postJson<{ priced: boolean; reason: UnpricedReason | null; repriced: Repriced }>('/api/cost/unpriced/lookup', target)

// ── One provider's models, priced ──────────────────────────────────────────
// The provider dialog's Pricing list: one row per model, saying what its
// calls are priced by right now, beside the fixes. It reads three sources
// that each know part of it: the registry (the models the provider lists,
// their published rates, the admin's settings), and the unpriced overview
// (what the last 30 days left unpriced, and what each setting prices).

/** A provider's published rate, as the registry lists it. Read-only. */
export type PublishedPrice = NonNullable<LlmEndpoint['providerPrices']>[number]
/** An admin's setting for one of the provider's models, as the registry
 *  lists it on the provider. */
export type AdminPrice = NonNullable<LlmEndpoint['adminPrices']>[number]

/** What a model's calls are priced by, in the order the api decides it — the
 *  provider's own charge first, which is per call and so never a state here.
 *  `unpriced` leads `published`: the ledger is the fact, and a published rate
 *  that covers no call (a variant the calls do not name) is not a price.
 *  `published` is a rate found by the model's own id; one a catalog lookup
 *  found by a stripped tag, date or path segment is `fuzzy`, and ranks below
 *  an admin's manual rate. */
export type PricingState = 'included' | 'unpriced' | 'published' | 'manual' | 'fuzzy' | 'none'

const finiteRate = (n: number | null | undefined): boolean => typeof n === 'number' && Number.isFinite(n) && n >= 0

/** A published rate the api can price with: input and output both a finite
 *  number, 0 or more (the priced view's `published_ok`). A stored rate that
 *  is not prices nothing, so the next source down does. A NaN or infinite
 *  rate reaches the client as null. */
export const usableRate = (p: Pick<PublishedPrice, 'in' | 'out'>): boolean => finiteRate(p.in) && finiteRate(p.out)

/** Found by the model's own id: a provider's own listing records no match
 *  kind, a catalog lookup records 'exact'. 'alias' and 'segment' are fuzzy. */
export const isExactRate = (p: Pick<PublishedPrice, 'matchKind'>): boolean => p.matchKind == null || p.matchKind === 'exact'

/** An admin's setting on a provider row, with what it prices once the
 *  overview has answered. */
export type PricingSetting = AdminPrice & Partial<Pick<PriceSetting, 'setBy' | 'updatedAt' | 'rowsPriced' | 'tokensPriced' | 'shadowed'>>

export interface ModelPricingRow {
  model: string
  /** On the provider's model list. A row that is not is usage or a setting
   *  under the provider's name for a model it no longer lists. */
  listed: boolean
  state: PricingState
  /** The model's usable published rate: the model-level one, else its first
   *  variant's (an OpenRouter endpoint's). It is the row's price only when it
   *  was found by the model's own id; a fuzzy one waits behind a manual rate. */
  published: PublishedPrice | null
  /** The catalog entry a fuzzy match prices the model as, or would without
   *  the admin's manual rate: the window's fuzzy row, else the published
   *  rate's. Null when the model's own id is priced, or nothing is. */
  closeMatch: string | null
  /** Every published rate the model has, variants included. */
  publishedCount: number
  /** The admin's setting, with what it prices when the overview has loaded. */
  setting: PricingSetting | null
  fuzzy: FuzzyPriced | null
  unpriced: UnpricedModel | null
}

/** One provider's pricing rows: its listed models in its own order, then
 *  anything else booked or priced under its name, by id. `endpoint` is the
 *  ledger's text, which is the provider's name. Rows booked with no model id
 *  are left out: nothing can price them. */
export function pricingRows(input: {
  endpoint: string
  models: readonly string[]
  published?: readonly PublishedPrice[]
  adminPrices?: readonly AdminPrice[]
  overview?: UnpricedOverview
}): ModelPricingRow[] {
  const { endpoint, overview } = input
  const ours = <T extends { endpoint: string }>(xs: readonly T[] | undefined): T[] => (xs ?? []).filter((x) => x.endpoint === endpoint)
  const unpriced = ours(overview?.unpriced).filter(canFix)
  const fuzzy = ours(overview?.fuzzy)
  // The overview's setting says what it prices; the registry's is there
  // first, and is the one left when the overview has not answered.
  const settings = new Map<string, PricingSetting>()
  for (const p of input.adminPrices ?? []) settings.set(p.model, { ...p })
  for (const p of ours(overview?.prices)) {
    settings.set(p.model, {
      model: p.model,
      mode: p.mode,
      in: p.in,
      out: p.out,
      cacheWrite: p.cacheWrite,
      cacheRead: p.cacheRead,
      note: p.note,
      setBy: p.setBy,
      updatedAt: p.updatedAt,
      rowsPriced: p.rowsPriced,
      tokensPriced: p.tokensPriced,
      shadowed: p.shadowed,
    })
  }
  const listed = [...new Set(input.models)]
  const others = [...new Set([...settings.keys(), ...unpriced.map((u) => u.model), ...fuzzy.map((f) => f.model)])]
    .filter((m) => !listed.includes(m))
    .sort((a, b) => a.localeCompare(b))
  return [...listed, ...others].map((model): ModelPricingRow => {
    const rates = (input.published ?? []).filter((p) => p.model === model)
    const usable = rates.filter(usableRate)
    const published = usable.find((p) => p.variant === '') ?? usable[0] ?? null
    const exact = published !== null && isExactRate(published)
    const setting = settings.get(model) ?? null
    const f = fuzzy.find((x) => x.model === model) ?? null
    const u = unpriced.find((x) => x.model === model) ?? null
    // The api's order: included, then an exact published rate, then the
    // admin's manual rate, then a fuzzy one (usage.rs, the priced view).
    const state: PricingState =
      setting?.mode === 'included'
        ? 'included'
        : u
          ? 'unpriced'
          : exact
            ? 'published'
            : setting?.mode === 'manual'
              ? 'manual'
              : f || published
                ? 'fuzzy'
                : 'none'
    const closeMatch = exact ? null : (f?.matchedId ?? published?.matchedId ?? null)
    return { model, listed: listed.includes(model), state, published, closeMatch, publishedCount: rates.length, setting, fuzzy: f, unpriced: u }
  })
}

/** Whether a provider's dialog lists Pricing. Every cloud provider's does. A
 *  self-hosted one's does while cloud usage or an admin's setting is still
 *  under its name: a ledger row keeps the class it was booked with, so calls
 *  made while the provider was Cloud stay cloud calls to price, and its
 *  dialog is the only place that can. Its own models are $0 and get no rows. */
export function showsPricing(
  ep: Pick<LlmEndpoint, 'name' | 'class' | 'adminPrices'>,
  overview: UnpricedOverview | undefined,
): boolean {
  return ep.class === 'cloud' || pricingRows({ endpoint: ep.name, models: [], adminPrices: ep.adminPrices, overview }).length > 0
}

/** How many of a provider's models have unpriced usage a fix can reach — the
 *  count its row on Language models carries. */
export const unpricedCount = (endpoint: string, overview: UnpricedOverview | undefined): number =>
  new Set((overview?.unpriced ?? []).filter((u) => u.endpoint === endpoint && canFix(u)).map((u) => u.model)).size

/** "$2 in · $8 out per 1M" for a published rate; a missing side reads "—". */
export function publishedLabel(p: Pick<PublishedPrice, 'in' | 'out'>): string {
  const side = (n: number | null) => (n === null ? '—' : rate(n))
  return `${side(p.in)} in · ${side(p.out)} out per 1M`
}

// ── Usage under a provider that is gone ────────────────────────────────────
// A ledger row keeps the endpoint text it was booked under, so the 30-day
// window can hold usage, and settings, under a name no provider has any more
// (it was removed or renamed), or under none. That history can still be
// priced (PUT /api/cost/prices takes any endpoint text, "" included), and it
// is listed under Removed providers on Language models, so pricing has one
// home even for a provider that has none.

export interface RemovedLedger {
  /** The ledger's endpoint text; '' for usage booked with no endpoint. */
  endpoint: string
  /** Models with unpriced usage a fix can reach. */
  unpriced: number
  /** Settings an admin made. */
  priced: number
  /** Models priced by a close match. */
  fuzzy: number
}

/** Every endpoint text the overview names that no configured provider
 *  carries, with what is under it; named ones first, by name, and usage with
 *  no endpoint last. */
export function removedLedgers(providerNames: readonly string[], overview: UnpricedOverview | undefined): RemovedLedger[] {
  const live = new Set(providerNames)
  const by = new Map<string, RemovedLedger>()
  const at = (endpoint: string) => {
    let r = by.get(endpoint)
    if (!r) by.set(endpoint, (r = { endpoint, unpriced: 0, priced: 0, fuzzy: 0 }))
    return r
  }
  for (const u of overview?.unpriced ?? []) if (!live.has(u.endpoint) && canFix(u)) at(u.endpoint).unpriced++
  for (const p of overview?.prices ?? []) if (!live.has(p.endpoint)) at(p.endpoint).priced++
  for (const f of overview?.fuzzy ?? []) if (!live.has(f.endpoint)) at(f.endpoint).fuzzy++
  const named = [...by.values()].filter((r) => r.endpoint !== '').sort((a, b) => a.endpoint.localeCompare(b.endpoint))
  return [...named, ...(by.has('') ? [by.get('')!] : [])]
}

/** A removed provider's row hint: what is already priced, "1 priced by an
 *  admin · 2 priced by a close match". The unpriced count is the row's chip,
 *  so the hint does not say it again; '' when nothing is priced. */
export function removedLedgerLine(r: RemovedLedger): string {
  return [
    r.priced > 0 ? `${r.priced} priced by an admin` : null,
    r.fuzzy > 0 ? `${r.fuzzy} priced by a close match` : null,
  ]
    .filter(Boolean)
    .join(' · ')
}

/** What the Removed providers list calls an endpoint text. */
export const removedLabel = (endpoint: string): string => (endpoint === '' ? 'No provider recorded' : endpoint)
