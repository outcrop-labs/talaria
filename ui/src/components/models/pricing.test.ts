import { describe, expect, it } from 'vitest'
import {
  REASON_CODES,
  canFix,
  canRetry,
  emptyPriceForm,
  endpointLabel,
  includedBody,
  manualBody,
  parseRate,
  priceFormOf,
  pricingRows,
  publishedLabel,
  reasonMeta,
  removedLabel,
  removedLedgerLine,
  removedLedgers,
  repricedLine,
  settingLabel,
  showsPricing,
  tokensLine,
  unpricedCount,
  unpricedSource,
  usableRate,
  type PriceSetting,
  type UnpricedModel,
  type UnpricedOverview,
} from './pricing'

describe('reasons', () => {
  it('labels every reason the api can send, and a failed source as a failure', () => {
    for (const code of REASON_CODES) expect(reasonMeta(code).label).toBeTruthy()
    expect(reasonMeta('source_failed').tone).toBe('danger')
    expect(reasonMeta('no_match').tone).toBe('warn')
    expect(reasonMeta('not_checked').tone).toBe('neutral')
    // A code this build does not know still renders, as itself.
    expect(reasonMeta('brand_new')).toEqual({ label: 'brand_new', tone: 'neutral' })
  })
})

describe('the row', () => {
  it('names rows booked without an endpoint', () => {
    expect(endpointLabel('')).toBe('(no endpoint)')
    expect(endpointLabel('openrouter')).toBe('openrouter')
  })

  it('offers Retry only where there is a configured endpoint to ask', () => {
    expect(canRetry({ endpoint: 'openai', endpointExists: true })).toBe(true)
    expect(canRetry({ endpoint: 'old-openai', endpointExists: false })).toBe(false)
    expect(canRetry({ endpoint: '', endpointExists: false })).toBe(false)
  })

  it('shows cache tokens only when there are some', () => {
    const m = { promptTokens: 1_200_000, completionTokens: 40_000, cacheWriteTokens: 0, cacheReadTokens: 0 }
    expect(tokensLine(m)).toBe('1.2M in · 40k out')
    expect(tokensLine({ ...m, cacheReadTokens: 900_000 })).toBe('1.2M in · 40k out · 900k cache')
  })
})

describe('the manual price form', () => {
  const target = { endpoint: 'openai', model: 'gpt-4.1-2025-04-14' }

  it('reads blank as not given and refuses what is not a non-negative amount', () => {
    expect(parseRate('')).toEqual({ ok: true, value: null })
    expect(parseRate(' 2.5 ')).toEqual({ ok: true, value: 2.5 })
    expect(parseRate('$0.30')).toEqual({ ok: true, value: 0.3 })
    expect(parseRate('0')).toEqual({ ok: true, value: 0 })
    expect(parseRate('-1')).toEqual({ ok: false })
    expect(parseRate('two')).toEqual({ ok: false })
  })

  it('needs input and output, sends cache rates when given, and null when not', () => {
    const blank = manualBody(target, emptyPriceForm())
    expect(blank).toEqual({ ok: false, error: 'Input and output rates are both required.' })
    const r = manualBody(target, { ...emptyPriceForm(), input: '2', output: '8', cacheRead: '0.5', note: '  OpenAI pricing page ' })
    expect(r).toEqual({
      ok: true,
      body: {
        endpoint: 'openai',
        model: 'gpt-4.1-2025-04-14',
        mode: 'manual',
        priceInPerMtok: 2,
        priceOutPerMtok: 8,
        priceCacheWritePerMtok: null,
        priceCacheReadPerMtok: 0.5,
        note: 'OpenAI pricing page',
      },
    })
  })

  it('names the field that is wrong', () => {
    const r = manualBody(target, { ...emptyPriceForm(), input: '2', output: '8', cacheWrite: 'lots' })
    expect(r).toEqual({ ok: false, error: 'Cache write must be a dollar amount per 1M tokens, 0 or more.' })
  })

  it('marks a model included with no rates at all', () => {
    expect(includedBody({ endpoint: 'zai-plan', model: 'glm-4.6' }, ' Z.ai Coding Plan ')).toEqual({
      endpoint: 'zai-plan',
      model: 'glm-4.6',
      mode: 'included',
      note: 'Z.ai Coding Plan',
    })
    expect(includedBody({ endpoint: '', model: 'm' }, '').note).toBeNull()
  })
})

describe('what a decision says', () => {
  it('never shows an included model as a bare $0', () => {
    expect(settingLabel({ mode: 'included', in: null, out: null, cacheWrite: null, cacheRead: null })).toBe(
      'Included in a plan · $0',
    )
    expect(settingLabel({ mode: 'manual', in: 2, out: 8, cacheWrite: null, cacheRead: 0.5 })).toBe(
      '$2 in · $8 out · $0.5 cache read per 1M',
    )
  })

  it('says how many past calls a save re-priced, and at what', () => {
    expect(repricedLine({ rows: 2, pricedRows: 2, unpricedRows: 0, tokens: 1, cost: 3.9, basis: 'manual' })).toBe(
      'Re-priced 2 past calls: $3.90 (manual).',
    )
    expect(repricedLine({ rows: 1, pricedRows: 1, unpricedRows: 0, tokens: 1, cost: 0, basis: 'included' })).toBe(
      'Re-priced 1 past call: included in a plan, $0.',
    )
    expect(repricedLine({ rows: 3, pricedRows: 0, unpricedRows: 3, tokens: 1, cost: 0, basis: null })).toBe(
      '3 past calls still have no price.',
    )
    expect(repricedLine({ rows: 3, pricedRows: 2, unpricedRows: 1, tokens: 1, cost: 1, basis: null })).toBe(
      'Re-priced 2 past calls: $1.00; 1 still unpriced.',
    )
    expect(repricedLine({ rows: 0, pricedRows: 0, unpricedRows: 0, tokens: 0, cost: 0, basis: null })).toBe(
      'No calls in the last 30 days to re-price.',
    )
  })
})

describe('the spend legend', () => {
  it('labels an included model instead of showing a bare $0', async () => {
    const { modelCostLabel } = await import('@/lib/cost.svelte')
    expect(modelCostLabel({ cost: null, tokens: 10 })).toBe('unpriced')
    expect(modelCostLabel({ cost: 0, tokens: 1000, includedTokens: 1000 })).toBe('included in a plan')
    expect(modelCostLabel({ cost: 1.5, tokens: 3000, includedTokens: 1000 })).toBe('$1.50 + 1.0k included')
    expect(modelCostLabel({ cost: 1.5, tokens: 3000 })).toBe('$1.50')
  })
})

describe('the review follow-ups', () => {
  it('offers no fixes for rows with no model, and refuses a manual $0 / $0', async () => {
    const { canFix, manualBody: body, emptyPriceForm: form } = await import('./pricing')
    expect(canFix({ model: '' })).toBe(false)
    expect(canFix({ model: 'gpt-5' })).toBe(true)
    expect(body({ endpoint: 'e', model: 'm' }, { ...form(), input: '0', output: '0' })).toEqual({
      ok: false,
      error: 'A $0 rate is “Included in a plan”. Mark the model included instead.',
    })
  })

  it('accepts a suggestion as a manual rate that says where it came from', async () => {
    const { suggestionBody, suggestionLabel, pricedAsLabel } = await import('./pricing')
    const s = { matchedId: 'openai/gpt-oss-120b', in: 0.02, out: 0.076, cacheWrite: null, cacheRead: 0.018 }
    expect(suggestionBody({ endpoint: 'fireworks', model: 'accounts/fireworks/models/gpt-oss-120b' }, s)).toMatchObject({
      mode: 'manual',
      priceInPerMtok: 0.02,
      priceOutPerMtok: 0.076,
      priceCacheReadPerMtok: 0.018,
      note: "OpenRouter's rate for openai/gpt-oss-120b, accepted as a suggestion",
    })
    expect(suggestionLabel(s)).toBe('$0.02 in · $0.076 out · $0.018 cache read per 1M')
    expect(pricedAsLabel('openai/gpt-4o')).toBe('priced as openai/gpt-4o (fuzzy match)')
  })

  it('labels a fuzzy match in the legend and an included-only agent as included', async () => {
    const { modelCostLabel, agentCostLabel } = await import('@/lib/cost.svelte')
    expect(modelCostLabel({ cost: 2.5, tokens: 1000, pricedAs: 'openai/gpt-4o' })).toBe('$2.50, priced as openai/gpt-4o (fuzzy match)')
    expect(agentCostLabel({ cost: 0, prompt: 10, completion: 5, includedTokens: 15 })).toBe('included')
    expect(agentCostLabel({ cost: 0, prompt: 10, completion: 5 })).toBe('$0')
    expect(agentCostLabel({ cost: 1.5, prompt: 10, completion: 5, includedTokens: 3 })).toBe('$1.50')
  })
})

describe("a provider's pricing rows", () => {
  const reason = { code: 'no_match', text: 'No published price.' }
  const unpriced = (model: string, endpoint = 'zai'): UnpricedModel => ({
    endpoint,
    endpointExists: endpoint !== 'gone',
    provider: 'custom',
    model,
    generations: 4,
    promptTokens: 1000,
    completionTokens: 200,
    cacheWriteTokens: 0,
    cacheReadTokens: 0,
    tokens: 1200,
    firstSeen: null,
    lastSeen: null,
    reason,
  })
  const setting = (model: string, mode: 'manual' | 'included', over: Partial<PriceSetting> = {}): PriceSetting => ({
    endpoint: 'zai',
    model,
    mode,
    in: mode === 'manual' ? 2 : null,
    out: mode === 'manual' ? 8 : null,
    cacheWrite: null,
    cacheRead: null,
    note: null,
    setBy: 'jon@example.com',
    updatedAt: null,
    rowsPriced: 3,
    tokensPriced: 900,
    shadowed: false,
    ...over,
  })
  const pub = (model: string, variant = '') => ({ model, variant, in: 1, out: 4, source: 'openrouter', fetchedAt: '2026-12-01T00:00:00Z' })
  // A catalog hit as the oracle stores it: under the ledger's own model id,
  // model-level, with how it matched and what (registry.rs lists both).
  const guessed = (model: string, matchedId: string, matchKind = 'alias') => ({
    ...pub(model),
    source: 'openrouter.catalog',
    matchedId,
    matchKind,
  })

  it('says what each listed model is priced by, in the order the api decides it', () => {
    const rows = pricingRows({
      endpoint: 'zai',
      models: ['glm-4.6', 'glm-4.5', 'glm-air', 'gpt-4o-2024', 'glm-new', 'glm-plain'],
      published: [pub('glm-4.5'), pub('glm-4.6'), guessed('gpt-4o-2024', 'openai/gpt-4o')],
      overview: {
        unpriced: [unpriced('glm-new')],
        prices: [setting('glm-4.6', 'included'), setting('glm-air', 'manual')],
        fuzzy: [{ endpoint: 'zai', model: 'gpt-4o-2024', matchedId: 'openai/gpt-4o', matchKind: 'alias', generations: 1, tokens: 10, cost: 0.1 }],
      },
    })
    expect(rows.map((r) => [r.model, r.state])).toEqual([
      // Included beats a published price: a catalog cannot know the plan.
      ['glm-4.6', 'included'],
      ['glm-4.5', 'published'],
      ['glm-air', 'manual'],
      ['gpt-4o-2024', 'fuzzy'],
      ['glm-new', 'unpriced'],
      ['glm-plain', 'none'],
    ])
    expect(rows.every((r) => r.listed)).toBe(true)
    expect(rows[0]!.setting).toMatchObject({ mode: 'included', rowsPriced: 3, setBy: 'jon@example.com' })
    expect(rows[3]).toMatchObject({ closeMatch: 'openai/gpt-4o', published: { matchKind: 'alias' } })
    expect(rows[1]!.closeMatch).toBeNull()
  })

  it('ranks a manual rate above a close match and below a match by the model\'s own id, as the api does', () => {
    const rows = pricingRows({
      endpoint: 'zai',
      models: ['gpt-4o-2024', 'llama-v3p1', 'gpt-4o', 'claude-x'],
      published: [
        guessed('gpt-4o-2024', 'openai/gpt-4o'),
        guessed('llama-v3p1', 'meta-llama/llama-3.1', 'segment'),
        guessed('gpt-4o', 'openai/gpt-4o', 'exact'),
        { ...pub('claude-x'), matchKind: null },
      ],
      overview: {
        unpriced: [],
        prices: [setting('gpt-4o-2024', 'manual'), setting('gpt-4o', 'manual', { shadowed: true, rowsPriced: 0 })],
        // The window lists no fuzzy row for gpt-4o-2024: the manual rate
        // prices its calls.
        fuzzy: [{ endpoint: 'zai', model: 'llama-v3p1', matchedId: 'meta-llama/llama-3.1', matchKind: 'segment', generations: 2, tokens: 40, cost: 0.01 }],
      },
    })
    expect(rows.map((r) => [r.model, r.state, r.closeMatch])).toEqual([
      // The admin's rate overrides the guess, and the row still names it.
      ['gpt-4o-2024', 'manual', 'openai/gpt-4o'],
      ['llama-v3p1', 'fuzzy', 'meta-llama/llama-3.1'],
      // Found by its own id: the published rate wins, the manual one waits.
      ['gpt-4o', 'published', null],
      // A provider's own listing records no match kind: exact.
      ['claude-x', 'published', null],
    ])
  })

  it('reads a close match from the registry alone, before the overview answers or with no calls in the window', () => {
    const [row] = pricingRows({ endpoint: 'zai', models: ['gpt-4o-2024'], published: [guessed('gpt-4o-2024', 'openai/gpt-4o', 'segment')] })
    expect(row).toMatchObject({ state: 'fuzzy', closeMatch: 'openai/gpt-4o', fuzzy: null })
  })

  it('skips a published rate the api cannot price with, so a manual rate prices the calls', () => {
    const unusable = [
      { ...pub('a'), in: null },
      { ...pub('b'), out: null },
      { ...pub('c'), in: -1 },
    ]
    for (const p of unusable) expect(usableRate(p), p.model).toBe(false)
    expect(usableRate(pub('d'))).toBe(true)
    expect(usableRate({ in: 0, out: 0 })).toBe(true)
    const rows = pricingRows({
      endpoint: 'zai',
      models: ['a', 'b', 'c'],
      published: unusable,
      overview: { unpriced: [], prices: [setting('a', 'manual'), setting('b', 'manual')] },
    })
    expect(rows.map((r) => [r.model, r.state])).toEqual([
      ['a', 'manual'],
      ['b', 'manual'],
      ['c', 'none'],
    ])
    expect(rows.every((r) => r.published === null && r.publishedCount === 1)).toBe(true)
  })

  it('calls a model unpriced while the ledger says so, even with a published rate for another variant', () => {
    const [row] = pricingRows({
      endpoint: 'openrouter',
      models: ['z-ai/glm-4.6'],
      published: [pub('z-ai/glm-4.6', 'z-ai')],
      overview: { unpriced: [unpriced('z-ai/glm-4.6', 'openrouter')], prices: [] },
    })
    expect(row).toMatchObject({ state: 'unpriced', publishedCount: 1 })
    expect(row!.published?.variant).toBe('z-ai')
  })

  it('reads the model-level published rate first, and keeps a manual rate a published price beats', () => {
    const [row] = pricingRows({
      endpoint: 'zai',
      models: ['glm-4.5'],
      published: [pub('glm-4.5', 'fast'), pub('glm-4.5')],
      overview: { unpriced: [], prices: [setting('glm-4.5', 'manual', { shadowed: true, rowsPriced: 0 })] },
    })
    expect(row).toMatchObject({ state: 'published', publishedCount: 2, setting: { mode: 'manual', shadowed: true } })
    expect(row!.published?.variant).toBe('')
  })

  it("lists what is booked or priced under the provider's name that it no longer lists, after its own models", () => {
    const rows = pricingRows({
      endpoint: 'zai',
      models: ['glm-4.6'],
      overview: { unpriced: [unpriced('old-b'), unpriced('', 'zai')], prices: [setting('old-a', 'manual')] },
    })
    expect(rows.map((r) => [r.model, r.listed])).toEqual([
      ['glm-4.6', true],
      ['old-a', false],
      ['old-b', false],
    ])
  })

  it("never shows another provider's usage, and takes the registry's settings until the overview answers", () => {
    const rows = pricingRows({
      endpoint: 'zai',
      models: ['glm-4.6'],
      adminPrices: [{ model: 'glm-4.6', mode: 'included', in: null, out: null, cacheWrite: null, cacheRead: null, note: 'Coding Plan' }],
    })
    expect(rows).toEqual([expect.objectContaining({ model: 'glm-4.6', state: 'included', setting: expect.objectContaining({ note: 'Coding Plan' }) })])
    const other = pricingRows({ endpoint: 'zai', models: [], overview: { unpriced: [unpriced('x', 'openai')], prices: [setting('y', 'manual', { endpoint: 'openai' })] } })
    expect(other).toEqual([])
  })

  it('lists Pricing on every cloud provider, and on a self-hosted one only while cloud history is under its name', () => {
    const cloud = { name: 'zai', class: 'cloud' as const, adminPrices: [] }
    const local = { name: 'zai', class: 'local' as const, adminPrices: [] }
    expect(showsPricing(cloud, undefined)).toBe(true)
    expect(showsPricing(local, undefined)).toBe(false)
    expect(showsPricing(local, { unpriced: [], prices: [] })).toBe(false)
    // Calls booked while it was Cloud stay cloud calls to price.
    expect(showsPricing(local, { unpriced: [unpriced('glm-4.6')], prices: [] })).toBe(true)
    expect(showsPricing(local, { unpriced: [], prices: [setting('glm-4.6', 'included')] })).toBe(true)
    expect(
      showsPricing(local, {
        unpriced: [],
        prices: [],
        fuzzy: [{ endpoint: 'zai', model: 'm', matchedId: 'x/m', matchKind: 'segment', generations: 1, tokens: 1, cost: 0 }],
      }),
    ).toBe(true)
    // A setting the registry lists counts before the overview answers.
    expect(
      showsPricing({ ...local, adminPrices: [{ model: 'm', mode: 'manual', in: 1, out: 2, cacheWrite: null, cacheRead: null, note: null }] }, undefined),
    ).toBe(true)
    // Another provider's history, or a row no fix can reach, is not this one's.
    expect(showsPricing(local, { unpriced: [unpriced('m', 'openai'), unpriced('', 'zai')], prices: [] })).toBe(false)
  })

  it('counts the models a fix can reach for the provider row', () => {
    const overview: UnpricedOverview = { unpriced: [unpriced('a'), unpriced('b'), unpriced('', 'zai'), unpriced('a', 'openai')], prices: [] }
    expect(unpricedCount('zai', overview)).toBe(2)
    expect(unpricedCount('openai', overview)).toBe(1)
    expect(unpricedCount('zai', undefined)).toBe(0)
  })

  it('starts a change from the rate that is set, and an included model from its note alone', () => {
    expect(priceFormOf(setting('m', 'manual', { cacheRead: 0.2, note: 'From the page' }))).toEqual({
      input: '2',
      output: '8',
      cacheWrite: '',
      cacheRead: '0.2',
      note: 'From the page',
    })
    expect(priceFormOf(setting('m', 'included', { note: 'Coding Plan' }))).toEqual({ ...emptyPriceForm(), note: 'Coding Plan' })
    expect(priceFormOf(null)).toEqual(emptyPriceForm())
  })

  it('says a published rate per 1M, with a dash for a side the source left out', () => {
    expect(publishedLabel({ in: 0.6, out: 2.2 })).toBe('$0.6 in · $2.2 out per 1M')
    expect(publishedLabel({ in: null, out: 2 })).toBe('— in · $2 out per 1M')
  })
})

describe('usage under a provider that is gone', () => {
  const row = (endpoint: string, model = 'm'): UnpricedModel => ({
    endpoint,
    endpointExists: false,
    provider: null,
    model,
    generations: 1,
    promptTokens: 1,
    completionTokens: 1,
    cacheWriteTokens: 0,
    cacheReadTokens: 0,
    tokens: 2,
    firstSeen: null,
    lastSeen: null,
    reason: { code: 'endpoint_gone', text: 'Removed.' },
  })

  it('lists every endpoint text no provider carries, named ones first and no endpoint last', () => {
    const overview: UnpricedOverview = {
      unpriced: [row('zai'), row(''), row('old-or', 'a'), row('old-or', 'b'), row('old-or', '')],
      prices: [
        { endpoint: 'old-groq', model: 'llama', mode: 'manual', in: 1, out: 1, cacheWrite: null, cacheRead: null, note: null, setBy: null, updatedAt: null, rowsPriced: 0, tokensPriced: 0, shadowed: false },
      ],
      fuzzy: [{ endpoint: 'old-or', model: 'c', matchedId: 'x/c', matchKind: 'segment', generations: 1, tokens: 1, cost: 0 }],
    }
    expect(removedLedgers(['zai'], overview)).toEqual([
      { endpoint: 'old-groq', unpriced: 0, priced: 1, fuzzy: 0 },
      { endpoint: 'old-or', unpriced: 2, priced: 0, fuzzy: 1 },
      { endpoint: '', unpriced: 1, priced: 0, fuzzy: 0 },
    ])
    expect(removedLedgers(['zai'], undefined)).toEqual([])
  })

  it('says what is under each one, and names usage with no provider', () => {
    // The unpriced count is the row's chip, never the hint too.
    expect(removedLedgerLine({ endpoint: 'x', unpriced: 2, priced: 1, fuzzy: 0 })).toBe('1 priced by an admin')
    expect(removedLedgerLine({ endpoint: 'x', unpriced: 0, priced: 1, fuzzy: 3 })).toBe('1 priced by an admin · 3 priced by a close match')
    expect(removedLedgerLine({ endpoint: 'x', unpriced: 1, priced: 0, fuzzy: 0 })).toBe('')
    expect(removedLabel('')).toBe('No provider recorded')
    expect(removedLabel('old-or')).toBe('old-or')
  })

  it("never files a decision host's calls as a removed provider, a provider's count or a fix", () => {
    // `decide:<host id>` is no provider's name, gone or not: only the charge
    // on the host's own reply prices those calls, so they offer no fix.
    const decision: UnpricedModel = {
      ...row('decide:requesty', 'gpt-6-luna'),
      reason: { code: 'decision_host', text: 'A decision host\'s calls.' },
      decisionHost: 'requesty',
      decisionHostLabel: 'Requesty',
    }
    expect(canFix(decision)).toBe(false)
    expect(canFix({ model: 'm' })).toBe(true)
    expect(canFix({ model: '' })).toBe(false)
    const overview: UnpricedOverview = { unpriced: [decision, row('old-or')], prices: [] }
    expect(removedLedgers([], overview)).toEqual([{ endpoint: 'old-or', unpriced: 1, priced: 0, fuzzy: 0 }])
    expect(unpricedCount('decide:requesty', overview)).toBe(0)
    expect(pricingRows({ endpoint: 'decide:requesty', models: [], overview })).toEqual([])
    // The row names the host as the Decision models tab does.
    expect(unpricedSource(decision)).toBe('Requesty (decision host)')
    expect(unpricedSource({ ...decision, decisionHostLabel: undefined })).toBe('requesty (decision host)')
    expect(unpricedSource(row('openrouter'))).toBe('openrouter')
    expect(reasonMeta('decision_host').label).toBe('decision host')
  })
})
