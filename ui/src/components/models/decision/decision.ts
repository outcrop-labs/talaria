// The decision model as Models › Decision models shows it: the wire shapes of
// /api/admin/decide and its host routes, and what each host card, the picker,
// a Test result and each site's row say about them. Pure, so vitest's node
// environment loads it.
import type { Fact } from '@/components/admin/facts'
import { inferClass } from '@/lib/models'

// ── The registry ─────────────────────────────────────────────────────────────

/** One preset a host is made from, as the api lists it — in its pinned order
 *  (Off, Cloud A–Z, Self-hosted A–Z, Custom, the built-in host). Nothing is
 *  ordered or flagged as recommended, and nothing here reorders it. */
export interface Preset {
  id: string
  label: string
  /** The line under the label in the add-host list. */
  sub: string
  /** Where the judgment is made. */
  country: string
  hosting: 'cloud' | 'selfHosted' | 'inferred'
  base: string | null
  defaultUrl: string | null
  key: 'required' | 'optional' | 'none'
  borrows: boolean
  needsUrl: boolean
  needsWire: boolean
  needsModel: boolean
  wire: string
  path: string
  catalog: {
    url: string
    auth: 'public' | 'withKey'
    kind: 'list' | 'info'
    /** Pinned against a reply a host served (true), or only against the
     *  vendor's documentation of one: docs-sourced. */
    observed: boolean
  } | null
  fallbackModels: string[]
  fallbackSource: string | null
  logo: string | null
  docs: string
  builtin: boolean
  primitives: string[]
  fansOut: boolean
  calibration: string
  /** Every request on this preset's wire must name a model, whoever hosts
   *  it (OpenAI Decisions) — read for a custom endpoint declaring the wire. */
  modelRequired: boolean
}

/** A host as the api lists it: never a key, only whether there is one. */
export interface DecideHost {
  id: string
  preset: string
  label: string
  url?: string | null
  wire?: string | null
  path?: string | null
  hasKey: boolean
  /** The Language-models endpoint this host borrows its key from. */
  keyFrom?: { id: string; name: string | null; exists: boolean; lends: boolean } | null
  /** The key came from a v1 row, saved before each host kept its own. */
  legacyKey: boolean
  status: { state: 'ok' | 'warn' | 'idle'; word: string; note: string | null }
  /** Where its decision requests go. */
  route?: string | null
  inUse: boolean
  builtin: boolean
}

/** THE PICK: one model on one host. `endpoint` names the Language-models
 *  endpoint for a pick on Your language models. */
export interface Pick {
  host: string
  endpoint?: string | null
  model?: string | null
}

export interface UseStatus {
  state: 'off' | 'ready' | 'unusable' | 'host-removed'
  reason?: string
}

/** One model a host's catalog lists. `facts` are what the host states about
 *  it (a catalog may say yes, never no). On Your language models a row also
 *  names its endpoint. */
export interface CatalogModel {
  id: string
  name?: string
  description?: string
  released?: string
  /** The decision route the catalog names for this model. */
  route?: string
  facts: Record<string, unknown>
  endpoint?: string
  endpointName?: string
}

/** A host's catalog as the models route answers it, or as the GET caches it. */
export interface CatalogReply {
  models: CatalogModel[]
  source: 'live' | 'documented' | 'endpoints' | null
  fetchedAt?: number | null
  /** A failed read, in the host's own words. */
  note?: string
  /** The catalog does not mark which models decide, so every one is listed. */
  caveat?: string
  /** Which documented reader answered (a custom endpoint). */
  reader?: string
  fallbackSource?: string | null
}

/** The cached form under `catalogs` on the GET (`at` where the route says
 *  `fetchedAt`). */
export type CachedCatalog = Omit<CatalogReply, 'fetchedAt'> & { at?: number }

/** One primitive's outcome in a Test. `latencyMs` is the time of the request
 *  that answered it, and `fanned` how many answers that one request gave: a
 *  chat host asks one question per request, a System One host all of them in
 *  one (absent from an api that predates it). */
export type Outcome =
  | { answered: true; calibrated: boolean; answer: unknown; certainty?: number; latencyMs?: number; fanned?: number; model?: string | null }
  | { answered: false; kind: string; status?: number; message: string }

/** An answer's time as the Test says it: its own request's, or — when one
 *  request answered several — that request's, saying it was shared. */
export function latencyWords(o: { latencyMs?: number; fanned?: number }): string | null {
  if (o.latencyMs === undefined) return null
  const ms = `${o.latencyMs.toLocaleString('en-US')} ms`
  return (o.fanned ?? 1) > 1 ? `${ms}, one request for ${o.fanned} answers` : ms
}

/** One kept Test, as GET /api/admin/decide's `probes` reads it. The server
 *  owns it: `running` while the task runs, `interrupted` when the api
 *  restarted under it or it ran past its deadline, then the result. */
export interface Probe {
  state: 'running' | 'done' | 'interrupted'
  startedAt?: number
  at?: number
  ok?: boolean
  model?: string | null
  latencyMs?: number
  outcomes?: Record<string, Outcome>
  refusal?: { kind: string; status?: number; message: string }
}

/** What POST …/hosts/{id}/test answers: the result a probe entry keeps. */
export type TestResult = Omit<Probe, 'state'>

export interface DecideData {
  presets: Preset[]
  wires: string[]
  hosts: DecideHost[]
  use: Pick | null
  useStatus: UseStatus
  timeoutMs: number | null
  defaultTimeoutMs: number
  catalogs: Record<string, CachedCatalog>
  probes: Record<string, Probe>
  shadow: SiteShadow[]
  sites: Site[]
  speechRooms: Array<{ id: string; name: string; agents: number }>
}

/** GET /api/admin/decide?view=pick: the pick in words, and nothing else. */
export interface PickView {
  use: Pick | null
  useStatus: UseStatus
  hostLabel: string | null
  endpointName: string | null
}

export const BUILTIN_HOST = 'providers'

export const PRIMITIVE_LABEL: Record<string, string> = {
  noul: 'Yes or no',
  choice: 'Pick one',
  score: 'How much',
}

// A wire is named for its shape, never its route: `decisions` is OpenAI's
// Decisions shape wherever it is posted (Perplexity's /v1/decisions takes the
// System One body and is `systemone`).
const WIRE_LABEL: Record<string, string> = {
  systemone: 'System One',
  decisions: 'OpenAI Decisions',
  chat: 'Chat',
  predict: 'Classifier',
}
export const wireLabel = (w: string) => WIRE_LABEL[w] ?? w

const CALIBRATION_NOTE: Record<string, string> = {
  native: 'The model reports calibrated probabilities itself',
  classifier: 'A classification head',
  logprobs: 'Token logprobs, so missing where the endpoint does not serve them',
}

/** The presets a host can be ADDED from, in the api's order. */
export const addablePresets = (presets: Preset[]) => presets.filter((p) => p.id !== 'off' && !p.builtin)

export const presetOf = (presets: Preset[], id: string) => presets.find((p) => p.id === id)

/** The provider a host's mark is drawn for: the preset's own logo where
 *  Simple Icons has the brand, else its id (a monogram). Never guessed. */
export const markProvider = (preset: Preset | undefined) => preset?.logo ?? preset?.id ?? 'custom'

/** The wire a host speaks: its declared one where the preset asks, else the
 *  preset's own. */
export const hostWire = (host: DecideHost, preset: Preset | undefined) =>
  (preset?.needsWire ? host.wire : preset?.wire) ?? null

/** What a wire can answer — its capability sheet. */
export interface Sheet {
  primitives: string[]
  fansOut: boolean
  calibration: string
}

/** The preset whose word on a wire a host takes: its own, or — for a host
 *  that declares its wire (a custom endpoint) — one that speaks that wire. */
function wirePreset(host: DecideHost, preset: Preset | undefined, presets: Preset[]): Preset | null {
  if (!preset) return null
  const wire = hostWire(host, preset)
  if (!wire) return null
  return (preset.needsWire ? presets.find((p) => !p.needsWire && p.id !== 'off' && p.wire === wire) : preset) ?? null
}

/** THE SHEET BELONGS TO THE WIRE. A host that declares its wire (a custom
 *  endpoint) answers what that wire answers, read off a preset that speaks
 *  it — never a table of our own beside the api's. */
export function hostSheet(host: DecideHost, preset: Preset | undefined, presets: Preset[]): Sheet | null {
  const from = wirePreset(host, preset, presets)
  return from ? { primitives: from.primitives, fansOut: from.fansOut, calibration: from.calibration } : null
}

/** MUST A PICK ON THIS HOST NAME A MODEL? Its preset says so, or the wire it
 *  speaks does: a custom endpoint declaring OpenAI Decisions is never picked
 *  alone, since every request on that wire names its model. The api's
 *  `pick_needs_model`, read off the api's presets the way the sheet is. */
export function hostNeedsModel(host: DecideHost, preset: Preset | undefined, presets: Preset[]): boolean {
  if (!preset) return false
  return preset.needsModel || wirePreset(host, preset, presets)?.modelRequired === true
}

/** The route a custom host's wire posts to when it names none: the one the
 *  presets that speak that wire use most — read off the api's presets, not a
 *  table of ours. */
export function wirePath(presets: Preset[], wire: string): string {
  const counts = new Map<string, number>()
  for (const p of presets) {
    if (p.needsWire || p.id === 'off' || p.wire !== wire || !p.path) continue
    counts.set(p.path, (counts.get(p.path) ?? 0) + 1)
  }
  return [...counts.entries()].sort((a, b) => b[1] - a[1])[0]?.[0] ?? ''
}

/** A base URL as typed, once it is an address a lender can be matched
 *  against; null while it is not one yet. */
export const lenderUrl = (raw: string): string | null => {
  const u = raw.trim()
  return /^https?:\/\/[^\s/?#]+/i.test(u) ? u : null
}

// ── Where a host runs ────────────────────────────────────────────────────────

export type HostClass = 'local' | 'cloud' | 'builtin'

/** Self-hosted or cloud: the preset's own word, or — for a URL the operator
 *  typed — the rule Language models infers an endpoint's class by. A
 *  self-hosted preset (LM Studio) at a public address is that address's
 *  class too: what you run is your hardware only on your own network. */
export function hostClass(host: DecideHost, preset: Preset | undefined): HostClass {
  if (host.builtin) return 'builtin'
  if (preset?.hosting === 'cloud') return 'cloud'
  if (preset?.hosting === 'selfHosted' && !host.url) return 'local'
  return inferClass(host.url ?? preset?.base ?? null)
}

/** The host cards' groups, in the page's order. */
export function hostGroups(hosts: DecideHost[], presets: Preset[]): Array<{ title: string; hosts: DecideHost[] }> {
  const by = (c: HostClass) => hosts.filter((h) => hostClass(h, presetOf(presets, h.preset)) === c)
  return [
    { title: 'Self-hosted', hosts: by('local') },
    { title: 'Cloud', hosts: by('cloud') },
    { title: 'From Language models', hosts: by('builtin') },
  ]
}

/** Where a host's judgments are made, as a fact: the preset's word, or "your
 *  hardware" for an operator URL on your own network. A preset that is not
 *  a cloud may say "your hardware" itself (TEI's and LM Studio's do); at an
 *  address that is not on your network that is not true, so it never reads
 *  that way — and the egress notice, which keys on it, still fires. */
export function runsIn(host: DecideHost, preset: Preset | undefined): string {
  const cls = hostClass(host, preset)
  if (cls === 'local' && preset?.hosting !== 'selfHosted') return 'your hardware'
  if (cls === 'cloud' && preset && preset.hosting !== 'cloud' && /^your hardware/i.test(preset.country)) return 'wherever that address is'
  return preset?.country ?? '—'
}

/** THE EGRESS NOTICE: ticket and message text leaves the instance when the
 *  pick runs anywhere but your hardware. On Your language models, the
 *  endpoint's own class decides. */
export function egressNotice(
  host: DecideHost | undefined,
  preset: Preset | undefined,
  endpoint?: { name: string; class: 'local' | 'cloud' } | null,
): string | null {
  if (!host) return null
  if (host.builtin) {
    if (!endpoint || endpoint.class === 'local') return null
    return `Ticket and message text is sent to ${endpoint.name} to be judged, so it leaves your instance.`
  }
  if (runsIn(host, preset) === 'your hardware') return null
  const where = preset && /^[A-Z]{2}$/.test(preset.country) ? ` (${preset.country})` : ''
  return `Ticket and message text is sent to ${host.label}${where} to be judged, so it leaves your instance.`
}

/** THE ENDPOINT A PICK ON YOUR LANGUAGE MODELS RUNS ON: the one it names,
 *  or — for a pick saved before hosts, `endpoint:model` or a bare id — the
 *  one the api resolves it to (by id, name or provider before the colon,
 *  else the endpoint that serves the bare id). */
export function pickEndpoint<E extends { id: string; name: string; provider: string; models: string[] }>(
  pick: Pick | null | undefined,
  endpoints: readonly E[],
): E | undefined {
  if (!pick || pick.host !== BUILTIN_HOST) return undefined
  if (pick.endpoint) return endpoints.find((e) => e.id === pick.endpoint)
  const spec = pick.model ?? ''
  const at = spec.indexOf(':')
  if (at < 0) return endpoints.find((e) => e.models.includes(spec))
  const hint = spec.slice(0, at)
  return endpoints.find((e) => e.id === hint || e.name === hint || e.provider === hint)
}

/** A PICK SAVED BEFORE HOSTS, AS THE ROW IT NAMES: `endpoint:model` or a
 *  bare id on Your language models becomes the endpoint-form pick the api
 *  resolves it to, so the row of the model that answers reads as the
 *  decision model. Any other pick, or one that resolves to nothing, is
 *  returned as it is. */
export function resolvedPick<E extends { id: string; name: string; provider: string; models: string[] }>(
  pick: Pick | null | undefined,
  endpoints: readonly E[],
): Pick | null | undefined {
  if (!pick || pick.host !== BUILTIN_HOST || pick.endpoint) return pick
  const ep = pickEndpoint(pick, endpoints)
  if (!ep) return pick
  const spec = pick.model ?? ''
  const at = spec.indexOf(':')
  return { host: BUILTIN_HOST, endpoint: ep.id, model: at < 0 ? spec : spec.slice(at + 1) }
}

// ── A host card ──────────────────────────────────────────────────────────────

const plural = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : many}`

/** The line under a host's name: how many decision models it lists (or that
 *  its catalog was not read yet), where a host of your own is, and whether
 *  the decision model runs on it. */
export function hostHint(host: DecideHost, preset: Preset | undefined, catalog: CachedCatalog | CatalogReply | undefined): string {
  const n = catalog?.models.length
  const count = host.builtin
    ? `Chat models scored from logprobs${n !== undefined ? ` · ${n.toLocaleString()}` : ''}`
    : n !== undefined && (n > 0 || catalog?.source === 'live')
      ? plural(n, catalog?.source === 'documented' ? 'documented model' : 'decision model')
      : catalog?.note
        ? 'Catalog unavailable'
        : 'Catalog not read yet'
  const where = !host.builtin && preset?.needsUrl && host.url ? host.url : null
  return [count, where, host.inUse ? 'in use' : null].filter(Boolean).join(' · ')
}

/** What a host's card menu offers: "Add key" only where a key is missing and
 *  one can be stored. */
export function needsKey(host: DecideHost, preset: Preset | undefined): boolean {
  return !host.builtin && preset?.key !== 'none' && host.status.word === 'Needs a key'
}

/** The facts a host's dialog lists about the host itself: what its preset
 *  and wire declare, and where its requests go. */
export function hostFacts(host: DecideHost, preset: Preset | undefined, sheet: Sheet | null): Fact[] {
  if (!preset) return []
  const wire = hostWire(host, preset)
  const facts: Fact[] = [{ label: 'Speaks', value: wire ? wireLabel(wire) : 'Choose which wire this endpoint speaks' }]
  if (host.route) facts.push({ label: 'Sends to', value: host.route, mono: true })
  facts.push({ label: 'Runs in', value: runsIn(host, preset) })
  facts.push({ label: 'Catalog', value: catalogWords(preset) })
  if (sheet) {
    facts.push({ label: 'Answers', value: sentence(sheet.primitives.map((p) => PRIMITIVE_LABEL[p] ?? p)) })
    facts.push({ label: 'Per request', value: sheet.fansOut ? 'Several questions' : 'One question' })
    facts.push({ label: 'Confidence from', value: CALIBRATION_NOTE[sheet.calibration] ?? sheet.calibration })
  }
  if (preset.docs) facts.push({ label: 'Source', value: preset.docs, mono: true })
  return facts
}

/** How a preset finds its decision models, in words — and, where the reader
 *  was pinned only against documentation, that it is docs-sourced. */
export function catalogWords(preset: Preset): string {
  if (preset.builtin) return 'The models chosen on each Language-models endpoint'
  const c = preset.catalog
  if (!c) return preset.fallbackModels.length > 0 ? 'A documented list; this host publishes no decision catalog' : 'Read from the endpoint'
  const how = c.kind === 'info' ? 'The served model (/info)' : c.auth === 'public' ? 'Public catalog' : 'Catalog read with a key'
  return c.observed ? how : `${how}, docs-sourced`
}

const sentence = (parts: string[]) => parts.map((p, i) => (i === 0 ? p : p.toLowerCase())).join(', ')

// ── A catalog row ────────────────────────────────────────────────────────────

/** Vercel's catalog states zero retention and no prompt training per model
 *  as "all", "some" or "none" — of the providers it routes that model to. A
 *  fact is yes only: "none", or any other word, says nothing (as DeepInfra's
 *  `zdr: false` says nothing), and "none" is never shown beside a negative
 *  name to be misread as a promise. */
const promised = (word: unknown, fact: string): string | null =>
  word === 'all' ? fact : word === 'some' ? `${fact} on some providers` : null

/** What a host states about one model, in words — yes only, never no. */
export function modelFacts(row: CatalogModel): string[] {
  const f = row.facts ?? {}
  const out: string[] = []
  const push = (fact: string | null) => {
    if (fact) out.push(fact)
  }
  if (f.zdr === true) out.push('Zero data retention')
  else push(promised(f.zdr, 'Zero data retention'))
  push(promised(f.no_training, 'No prompt training'))
  if (typeof f.geolocation === 'string') out.push(`Runs in ${f.geolocation}`)
  else if (Array.isArray(f.geolocation) && f.geolocation.length > 0) out.push(`Runs in ${f.geolocation.join(', ')}`)
  if (Array.isArray(f.regions) && f.regions.length > 0) out.push(`Runs in ${f.regions.join(', ')}`)
  if (f.data_retention !== undefined && f.data_retention !== null) out.push(`Data retention: ${String(f.data_retention)}`)
  if (f.logprobs === 'listed') out.push('Provider lists logprobs')
  if (f.noLogprobs === true) out.push('The endpoint refused logprobs')
  if (Array.isArray(f.labels) && f.labels.length > 0) out.push(`Labels ${f.labels.join(', ')}`)
  if (row.released) out.push(`Released ${row.released}`)
  return out
}

/** TEI's one model, as its `/info` names it: what it serves, its labels, and
 *  whether the classifier wire reads them. */
export function teiLine(row: CatalogModel): { serves: string; labels: string[]; reads: boolean } | null {
  const f = row.facts ?? {}
  if (!('readsLabels' in f)) return null
  return { serves: row.id, labels: Array.isArray(f.labels) ? (f.labels as string[]) : [], reads: f.readsLabels === true }
}

// ── The picker ───────────────────────────────────────────────────────────────

const SEP = '␟'
export const OFF = 'off'
/** The trailing row that shows the language models with no confidence. */
export const SHOW_NO_CONFIDENCE = '␟more'

export const encodePick = (p: Pick | null | undefined): string =>
  p ? [p.host, p.endpoint ?? '', p.model ?? ''].join(SEP) : OFF

export function decodePick(value: string): Pick | null {
  if (value === OFF) return null
  const [host = '', endpoint = '', model = ''] = value.split(SEP)
  return { host, ...(endpoint ? { endpoint } : {}), ...(model ? { model } : {}) }
}

/** The key one Test is kept under: host, endpoint (Your language models
 *  only), model. */
export const probeKey = (p: Pick) => `${p.host}|${p.endpoint ?? ''}|${p.model ?? ''}`

/** THE TEST A PICK SHOWS: the server's kept entry, and nothing kept in the
 *  browser beside it. A Test this page is waiting on reads as running until
 *  the GET after it lands, keyed like the entry, so one pick's answer never
 *  shows under another. When the server forgets a host's Tests (a new URL,
 *  wire, path or key), they stop showing: an answer measured at the old
 *  address would read as current. */
export function shownProbe(
  probes: Record<string, Probe> | undefined,
  pick: Pick | null | undefined,
  waiting: Record<string, boolean>,
): Probe | undefined {
  if (!pick) return undefined
  const k = probeKey(pick)
  return waiting[k] ? { state: 'running' } : probes?.[k]
}

/** A classifier serves the one model it was started with: the HOST is the
 *  pick, and no model is named (a v1 classifier row upgrades that way). */
export const servesOne = (preset: Preset | undefined, wire: string | null) => !!preset && !preset.needsModel && wire === 'predict'

/** The pick one catalog row stands for: the host and the model, its
 *  endpoint on Your language models, or the host alone for a classifier. */
export function rowPick(host: DecideHost, preset: Preset | undefined, row: CatalogModel): Pick {
  if (host.builtin) return { host: host.id, endpoint: row.endpoint ?? null, model: row.id }
  if (servesOne(preset, hostWire(host, preset))) return { host: host.id }
  return { host: host.id, model: row.id }
}

/** Two picks name the same model on the same host. */
export const samePick = (a: Pick | null | undefined, b: Pick | null | undefined) => encodePick(a) === encodePick(b)

/** A probe that MEASURED no confidence: it answered, and no answer carried a
 *  probability. */
export function measuredNoConfidence(probe: Probe | undefined): boolean {
  if (!probe || probe.state !== 'done' || !probe.outcomes) return false
  const answered = Object.values(probe.outcomes).filter((o): o is Extract<Outcome, { answered: true }> => o.answered)
  return answered.length > 0 && answered.every((o) => !o.calibrated)
}

/** A language model with no confidence available: the endpoint refused
 *  logprobs (the gateway learned it), or its last Test answered with none.
 *  Filled by measurement, never by a list of hosts. */
export function noConfidence(row: CatalogModel, probe: Probe | undefined): boolean {
  return row.facts?.noLogprobs === true || measuredNoConfidence(probe)
}

export interface PickOption {
  value: string
  label: string
  sub: string
  /** For the mark: the provider and the name it is drawn for. */
  mark: { provider: string; name?: string } | null
}

/** THE PICKER'S OPTIONS, in order: Off; each host's decision models (its
 *  cached catalog, or its documented ids before one is read); the language
 *  models scored from logprobs; and — behind one trailing row until it is
 *  asked for — the language models with no confidence. The host is named in
 *  each row's sub-line. A pick no catalog lists any more stays selectable,
 *  first after Off, and says so. */
export function pickOptions(args: {
  presets: Preset[]
  hosts: DecideHost[]
  catalogs: Record<string, CachedCatalog | CatalogReply | undefined>
  probes: Record<string, Probe>
  current: Pick | null
  showNoConfidence: boolean
  modelName?: (id: string) => string | null | undefined
}): { options: PickOption[]; hiddenNoConfidence: number } {
  const { presets, hosts, catalogs, probes, current, showNoConfidence } = args
  const name = (id: string) => args.modelName?.(id) ?? null
  const opts: PickOption[] = [{ value: OFF, label: 'Off', sub: 'Every site runs its own path', mark: null }]
  const quiet: PickOption[] = []
  for (const h of hosts) {
    const preset = presetOf(presets, h.preset)
    const mark = { provider: markProvider(preset), name: h.builtin ? undefined : h.label }
    const cat = catalogs[h.id]
    if (h.builtin) {
      for (const m of cat?.models ?? []) {
        if (!m.endpoint) continue
        const p: Pick = { host: h.id, endpoint: m.endpoint, model: m.id }
        const label = name(m.id) ?? m.id
        const row: PickOption = {
          value: encodePick(p),
          label,
          sub: [label !== m.id ? m.id : null, m.endpointName ?? m.endpoint, 'Chat'].filter(Boolean).join(' · '),
          mark: { provider: 'custom', name: m.endpointName ?? undefined },
        }
        if (noConfidence(m, probes[probeKey(p)])) quiet.push({ ...row, sub: `${row.sub} · No confidence` })
        else opts.push(row)
      }
      continue
    }
    const wire = hostWire(h, preset)
    const kind = wire ? wireLabel(wire) : null
    const listed = cat?.models.length ? cat.models : (preset?.fallbackModels ?? []).map((id) => ({ id, facts: {} }) as CatalogModel)
    if (servesOne(preset, wire)) {
      const served = listed[0]?.id
      opts.push({ value: encodePick({ host: h.id }), label: h.label, sub: [served, h.label, kind].filter(Boolean).join(' · '), mark })
      continue
    }
    for (const m of listed) {
      const label = m.name ?? name(m.id) ?? m.id
      opts.push({
        value: encodePick({ host: h.id, model: m.id }),
        label,
        sub: [label !== m.id ? m.id : null, h.label, kind].filter(Boolean).join(' · '),
        mark,
      })
    }
    // A custom endpoint that lists nothing may serve the one model it was
    // started with: the host alone is a pick — unless its wire takes no
    // request without a model (OpenAI Decisions), where it is not offered.
    if (listed.length === 0 && preset && !hostNeedsModel(h, preset, presets)) {
      opts.push({ value: encodePick({ host: h.id }), label: h.label, sub: [h.label, kind].filter(Boolean).join(' · '), mark })
    }
  }
  const all = [...opts, ...quiet]
  const cur = current ? encodePick(current) : null
  if (cur && !all.some((o) => o.value === cur)) {
    const h = hosts.find((x) => x.id === current!.host)
    const label = current!.model ? (name(current!.model) ?? current!.model) : (h?.label ?? current!.host)
    // A pick on Your language models saved before hosts names its endpoint
    // inside the model (`endpoint:model`): it still resolves, so it is not
    // "no longer listed" — it is listed under the form it was saved in.
    const legacy = current!.host === BUILTIN_HOST && !current!.endpoint
    opts.splice(1, 0, {
      value: cur,
      label,
      sub: [h ? h.label : 'Host removed', legacy ? 'Saved before hosts' : 'No longer listed'].join(' · '),
      mark: h ? { provider: markProvider(presetOf(presets, h.preset)), name: h.builtin ? undefined : h.label } : null,
    })
  } else if (cur && quiet.some((o) => o.value === cur) && !showNoConfidence) {
    // The pick itself is never hidden behind the trailing row.
    const at = quiet.findIndex((o) => o.value === cur)
    opts.push(quiet.splice(at, 1)[0]!)
  }
  if (quiet.length === 0) return { options: opts, hiddenNoConfidence: 0 }
  if (showNoConfidence) return { options: [...opts, ...quiet], hiddenNoConfidence: 0 }
  return {
    options: [
      ...opts,
      {
        value: SHOW_NO_CONFIDENCE,
        label: `Show ${plural(quiet.length, 'model')} with no confidence`,
        sub: 'Language models that answered without probabilities. Sites never act on their answers.',
        mark: null,
      },
    ],
    hiddenNoConfidence: quiet.length,
  }
}

// ── The pick's state ─────────────────────────────────────────────────────────

/** A failed Test in one word, by the kind the server kept. Only a host that
 *  answered "no" refused; a host that took too long or could not be reached
 *  gave no answer, and one that answered in a shape the wire does not read
 *  is unreadable. */
const FAILED_WORD: Record<string, string> = {
  refused: 'Refused',
  declined: 'Declined',
  unreachable: 'No answer',
  unreadable: 'Unreadable',
  unusable: 'Not usable',
  'not-configured': 'Not usable',
}

/** The pick as a status dot and a word — never a chip. */
export function pickState(status: UseStatus | undefined, probe: Probe | undefined): {
  status: 'ok' | 'warn' | 'danger' | 'idle'
  word: string
  note?: string
} {
  if (!status || status.state === 'off') return { status: 'idle', word: 'Off' }
  if (status.state === 'host-removed') return { status: 'warn', word: 'Host removed', note: status.reason }
  if (status.state === 'unusable') return { status: 'warn', word: 'Not usable', note: status.reason }
  if (!probe) return { status: 'idle', word: 'Not tested' }
  if (probe.state === 'running') return { status: 'idle', word: 'Testing…' }
  if (probe.state === 'interrupted') return { status: 'warn', word: 'Interrupted' }
  if (probe.ok) return measuredNoConfidence(probe) ? { status: 'warn', word: 'No confidence' } : { status: 'ok', word: 'Answering' }
  return { status: 'danger', word: FAILED_WORD[probe.refusal?.kind ?? ''] ?? 'No answer', note: probe.refusal?.message }
}

/** "Decisions: Off" or "Decisions: <model> via <host>" — the overview tile's
 *  line. */
export function tileLine(view: PickView | undefined): string | null {
  if (!view) return null
  if (!view.use || view.useStatus.state === 'off') return 'Decisions: Off'
  if (view.useStatus.state === 'host-removed') return 'Decisions: host removed'
  const via = view.endpointName ?? view.hostLabel ?? view.use.host
  const what = view.use.model ? `${view.use.model} via ${via}` : via
  return view.useStatus.state === 'unusable' ? `Decisions: ${what}, not usable` : `Decisions: ${what}`
}

// ── A Test, as the result shows it ───────────────────────────────────────────

export interface TestRow {
  primitive: string
  label: string
  outcome: Outcome
}

/** A refusal as the result says it — the host's own words, word for word. */
export function refusalSentence(hostLabel: string, r: { kind: string; status?: number; message: string }): string {
  if (r.kind === 'refused') return `${hostLabel} refused${r.status !== undefined ? ` (${r.status})` : ''}: ${r.message}`
  if (r.kind === 'declined') return `The model declined: ${r.message}`
  return r.message
}

/** One Test's rows in the order the primitives were asked. */
export function testRows(result: TestResult | Probe | undefined): TestRow[] {
  const outcomes = result?.outcomes ?? {}
  return ['noul', 'choice', 'score']
    .filter((p) => p in outcomes)
    .map((p) => ({ primitive: p, label: PRIMITIVE_LABEL[p] ?? p, outcome: outcomes[p]! }))
}

// ── The capability sheet ─────────────────────────────────────────────────────

export type CapState = 'yes' | 'uncalibrated' | 'no' | 'declined' | 'unanswered' | 'untested' | 'unserved'

/** THREE LAYERS, NEVER A CATALOG'S NO. What the preset's wire declares (a
 *  primitive it cannot carry is unserved), then what the newest Test
 *  measured (answered with a probability, answered without one, refused by
 *  the host or declined by the model — with the words). A primitive the wire
 *  serves and nobody tested is untested, which is not a no; nor is one whose
 *  Test got no answer at all (a timeout, an unreachable host, a reply the
 *  wire cannot read): that measured the host, not the primitive. */
export function mergeCapabilities(
  sheet: Sheet | null,
  probe: Probe | undefined,
): Array<{ primitive: string; label: string; state: CapState; detail?: string }> {
  return ['noul', 'choice', 'score'].map((p) => {
    const label = PRIMITIVE_LABEL[p] ?? p
    if (!sheet?.primitives.includes(p)) return { primitive: p, label, state: 'unserved' as const }
    const o = probe?.state === 'done' ? probe.outcomes?.[p] : undefined
    if (!o) return { primitive: p, label, state: 'untested' as const }
    if (o.answered) return { primitive: p, label, state: o.calibrated ? ('yes' as const) : ('uncalibrated' as const) }
    const state: CapState = o.kind === 'refused' ? 'no' : o.kind === 'declined' ? 'declined' : 'unanswered'
    return { primitive: p, label, state, detail: o.message }
  })
}

// ── The address ──────────────────────────────────────────────────────────────

/** `?host=<id>`, read raw: sv-router would make a numeric id a number. */
export const readHostLink = (params: URLSearchParams): string | null => params.get('host') || null

/** The host a link opens: one the registry lists, nothing until it has
 *  answered, and nothing for an id it does not list. */
export const resolveHostLink = <H extends { id: string }>(id: string | null, hosts: readonly H[] | undefined): H | null =>
  (id && hosts?.find((h) => h.id === id)) || null

// ── Where it decides ─────────────────────────────────────────────────────────

// THE CENSUS — every place in Talaria that asks a decision model anything.
// Listed in full, including the sites this tab cannot switch: "where is a
// decision model being used" has to have one complete answer, or the answer
// is "nobody is sure".
export interface Site {
  id: string
  label: string
  primitive: string
  acts: string
  on: boolean
  floor: number
  defaultOn: boolean
  defaultFloor: number
  reads: string
  floorWhy: string
  switchLivesAt: string | null
  /** Where this site's numbers live when they are not in the shadow ledger.
   *  A guard finding IS the output, so there is no second answer to compare
   *  it against — a row that said "no comparisons yet" for ever would read
   *  as a bug rather than as the truth. */
  measuredAt: string | null
}

export interface SiteShadow {
  site: string
  compared: number
  acted: number
  answered: number
  agreed: number
  judgments: number
  calibrated: number
  models: Array<{ model: string; judgments: number }>
  tokensIn: number
  metered: number
  p50Ms: number | null
  p99Ms: number | null
  meanCertaintyWhenDisagreed: number | null
  provider: string | null
  newest: string | null
}

export interface LedgerRow {
  subjectRef: string | null
  baseline: string | null
  portAnswer: string | null
  certainty: number | null
  probability?: number | null
  calibrated: boolean
  model: string | null
  latencyMs: number | null
  tokensIn?: number | null
  fanned?: boolean
  agreed: boolean | null
  at: string | null
}

const num = (n: number) => n.toLocaleString()
export const pct = (n: number, d: number) => (d > 0 ? `${Math.round((n / d) * 100)}%` : '—')

/** A site's row status. Two models at one site outranks everything else,
 *  because it makes the agreement beside it describe neither of them. */
export function siteStatus(s: Site, m: SiteShadow | undefined): { status: 'ok' | 'warn' | 'idle'; word: string } {
  if (s.switchLivesAt) return { status: 'idle', word: 'Set elsewhere' }
  if (m && m.models.length > 1) return { status: 'warn', word: 'Mixed models' }
  if (s.on) return { status: 'ok', word: 'Deciding' }
  if (m && m.compared > 0) return { status: 'idle', word: 'Comparing' }
  return { status: 'idle', word: 'Off' }
}

/** What a site's own traffic measured, as facts. Decisions it made alone are
 *  counted apart from the comparisons: once a site is switched over there is
 *  no second answer, and folding them in would read as 100% agreement. */
export function siteFacts(m: SiteShadow): Fact[] {
  const facts: Fact[] = []
  if (m.compared > 0) {
    const silent = m.compared > m.answered ? `, silent on ${num(m.compared - m.answered)} of ${num(m.compared)}` : ''
    facts.push({ label: 'Agreement', value: `${pct(m.agreed, m.answered)} of ${num(m.answered)} answered${silent}` })
  }
  if (m.p50Ms !== null) facts.push({ label: 'Speed', value: `${num(m.p50Ms)} ms median, ${num(m.p99Ms ?? 0)} ms at the 99th percentile` })
  if (m.acted > 0) facts.push({ label: 'Decided alone', value: `${num(m.acted)} ${m.acted === 1 ? 'turn' : 'turns'} since it was turned on` })
  const only = m.models.length === 1 ? m.models[0] : undefined
  if (only) facts.push({ label: 'Answered by', value: only.model, mono: true })
  const total = m.compared + m.acted
  if (m.metered > 0) {
    const unmetered = m.metered < total ? `, ${num(total - m.metered)} reported none` : ''
    facts.push({ label: 'Cost', value: `${num(m.tokensIn)} input tokens over ${num(m.metered)} ${m.metered === 1 ? 'call' : 'calls'}${unmetered}` })
  } else if (total > 0) {
    facts.push({ label: 'Cost', value: 'This provider reports no token usage' })
  }
  return facts
}
