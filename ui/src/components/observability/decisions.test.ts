import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import {
  BUILTIN_HOST,
  decisionCostLabel,
  decisionFeatureName,
  decisionHostName,
  decisionLines,
  decisionUnpricedWhy,
  decisionsSummary,
  type DecisionLine,
} from './decisions'

const line = (over: Partial<DecisionLine> = {}): DecisionLine => ({
  feature: 'ticket-relevance',
  featureLabel: 'Ticket-thread gate',
  host: 'openrouter',
  hostLabel: 'OpenRouter',
  endpoint: null,
  provider: 'openrouter',
  llmModel: 'typesafe/jev-1.13-20260917',
  endpointClass: 'cloud',
  calls: 3,
  inputTokens: 1428,
  outputTokens: 210,
  cost: 0.00006,
  unpricedTokens: 0,
  basis: 'provider',
  medianMs: 812,
  ...over,
})

const src = (rel: string) => readFileSync(new URL(rel, import.meta.url), 'utf8')

describe('the Decisions group', () => {
  it('names a host as it is now, a pick on Your language models by its endpoint, and a removed host by its id', () => {
    expect(decisionHostName(line())).toBe('OpenRouter')
    expect(decisionHostName(line({ host: BUILTIN_HOST, hostLabel: 'Your language models', endpoint: 'openrouter' }))).toBe(
      'Your language models · openrouter',
    )
    expect(decisionHostName(line({ hostLabel: undefined, host: 'lab-tei' }))).toBe('lab-tei (removed)')
  })

  it("names who asked: the site's name, and an admin's Test", () => {
    expect(decisionFeatureName(line())).toBe('Ticket-thread gate')
    expect(decisionFeatureName({ feature: 'test' })).toBe('Test')
    expect(decisionFeatureName({ feature: 'someday-site' })).toBe('someday-site')
  })

  it('says a host you run is $0, never calls an unpriced line $0, and names what a partial line leaves out', () => {
    expect(decisionCostLabel(line())).toBe('$0.0001')
    expect(decisionCostLabel(line({ cost: 0, basis: 'local' }))).toBe('$0, your hardware')
    expect(decisionCostLabel(line({ cost: null, unpricedTokens: 424, basis: null }))).toBe('unpriced')
    expect(decisionCostLabel(line({ cost: 1.5, unpricedTokens: 2_000, basis: null }))).toBe('$1.50 + 2.0k tokens unpriced')
  })

  it('says why a line is unpriced: a decision host takes no price, an endpoint is priced on its provider', () => {
    expect(decisionUnpricedWhy(line())).toBeUndefined()
    expect(decisionUnpricedWhy(line({ unpricedTokens: 10 }))).toMatch(/no price can be set/)
    expect(decisionUnpricedWhy(line({ unpricedTokens: 10, host: BUILTIN_HOST }))).toMatch(/Language models/)
  })

  it('sums the group in one line that says no budget counts it', () => {
    const s = decisionsSummary({ calls: 12, inputTokens: 3_000, outputTokens: 400, cost: 0.0021, unpricedTokens: 0 })
    expect(s).toBe('12 requests, 3.4k tokens and $0.0021 in the last 30 days, counted in the spend above and against no LLM budget.')
    expect(decisionsSummary({ calls: 1, inputTokens: 5, outputTokens: 0, cost: 0, unpricedTokens: 0 })).toMatch(/^1 request, 5 tokens and \$0 /)
  })

  it('never calls an unpriced group $0, and claims only its priced part is in the spend', () => {
    // A host whose replies carry no charge (Requesty's captured reply has
    // usage and no cost): nothing priced — the api sends a null cost.
    const none = decisionsSummary({ calls: 3, inputTokens: 1_272, outputTokens: 0, cost: null, unpricedTokens: 1_272 })
    expect(none).toBe('3 requests and 1.3k tokens in the last 30 days, all unpriced, so none of it is in the spend above. No LLM budget counts them.')
    expect(none).not.toMatch(/\$0/)
    // Part priced, part not: the dollars and the unpriced tokens, each said.
    const mixed = decisionsSummary({ calls: 4, inputTokens: 984, outputTokens: 70, cost: 0.0013, unpricedTokens: 424 })
    expect(mixed).toBe(
      '4 requests, 1.1k tokens, $0.0013 + 424 tokens unpriced in the last 30 days. The $0.0013 is counted in the spend above; no LLM budget counts any of it.',
    )
    // Unpriced tokens beside a host you run ($0): the $0 is priced, the rest is not.
    expect(decisionsSummary({ calls: 2, inputTokens: 500, outputTokens: 0, cost: 0, unpricedTokens: 100 })).toMatch(/\$0 \+ 100 tokens unpriced/)
  })

  it('reads the group totals the api sends, by the names the Rust struct serializes', () => {
    const rust = src('../../../../api/crates/talaria-gateway/src/usage.rs')
    const struct = rust.slice(rust.indexOf('pub struct CostDecisions {'), rust.indexOf('pub struct CostOverview'))
    const camel = (s: string) => s.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase())
    const fields = [...struct.matchAll(/pub (\w+):/g)].map((m) => camel(m[1]!))
    expect(fields.sort()).toEqual(['calls', 'cost', 'inputTokens', 'outputTokens', 'rows', 'unpricedTokens'])
    // Its dollars are nullable, as the type here says.
    expect(struct).toMatch(/pub cost: Option</)
  })

  it('orders the lines by tokens, then calls, and an api with no group reads as none', () => {
    const lines = decisionLines({
      calls: 0,
      inputTokens: 0,
      outputTokens: 0,
      cost: 0,
      unpricedTokens: 0,
      rows: [line({ feature: 'a', inputTokens: 10, calls: 1 }), line({ feature: 'b', inputTokens: 900 }), line({ feature: 'c', inputTokens: 10, calls: 7 })],
    })
    expect(lines.map((l) => l.feature)).toEqual(['b', 'c', 'a'])
    expect(decisionLines(undefined)).toEqual([])
  })

  it('reads the members the api sends, by the names the Rust struct serializes', () => {
    // CostDecision in talaria-gateway usage.rs, camelCased.
    const rust = src('../../../../api/crates/talaria-gateway/src/usage.rs')
    const struct = rust.slice(rust.indexOf('pub struct CostDecision {'), rust.indexOf('pub struct CostDecisions'))
    const camel = (s: string) => s.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase())
    const fields = [...struct.matchAll(/pub (\w+):/g)].map((m) => camel(m[1]!))
    expect(fields.sort()).toEqual(Object.keys(line()).sort())
  })
})

describe('where the group is shown', () => {
  it('the Cost tab mounts it and keeps the per-agent count to agents', () => {
    const panel = src('./CostPanel.svelte')
    expect(panel).toContain('title="Decisions"')
    expect(panel).toContain('decisionsSummary(')
    expect(panel).toContain('agentGenerations')
  })

  it('Access & limits says decision calls are recorded under Cost and not counted', () => {
    const budgets = src('../../routes/app/ModelsBudgetsPanel.svelte')
    expect(budgets).toContain('Decision calls are recorded under Observability › Cost as Decisions and are not counted against these budgets.')
  })

  it('Cost by model keys a row by its model and class, as the api groups them, so one id served both ways never crashes the page', () => {
    // Two decision hosts serving the same model id, one on your hardware and
    // one in the cloud, are two rows of perModel with the same llmModel.
    const usage = readFileSync(new URL('../../../../api/crates/talaria-gateway/src/usage.rs', import.meta.url), 'utf8')
    expect(usage).toContain('group by llm_model, endpoint_class')
    expect(src('./SplitPanel.svelte')).toContain("{#each models as m (`${m.llmModel ?? ''}\\u0000${m.endpointClass ?? ''}`)}")
  })
})
