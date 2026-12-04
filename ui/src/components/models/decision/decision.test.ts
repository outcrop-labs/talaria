// What each census row and site detail on Models › Decision models says. These
// helpers lived under routes/, where vitest runs nothing, so they were never
// pinned; every branch is here now.
import { describe, expect, it } from 'vitest'
import { pct, siteFacts, siteStatus, type Site, type SiteShadow } from './decision'

const site = (over: Partial<Site> = {}): Site => ({
  id: 'ticket-relevance',
  label: 'Ticket gate',
  primitive: 'noul',
  acts: 'Decides whether a ticket message needs an agent.',
  on: false,
  floor: 0.8,
  defaultOn: false,
  defaultFloor: 0.8,
  reads: 'lean',
  floorWhy: '',
  switchLivesAt: null,
  measuredAt: null,
  ...over,
})

const shadow = (over: Partial<SiteShadow> = {}): SiteShadow => ({
  site: 'ticket-relevance',
  compared: 0,
  acted: 0,
  answered: 0,
  agreed: 0,
  judgments: 0,
  calibrated: 0,
  models: [],
  tokensIn: 0,
  metered: 0,
  p50Ms: null,
  p99Ms: null,
  meanCertaintyWhenDisagreed: null,
  provider: null,
  newest: null,
  ...over,
})

const two = [
  { model: 'jev-1.14', judgments: 3 },
  { model: 'jev-1.13', judgments: 2 },
]

describe('pct', () => {
  it('rounds to a whole percent, and says nothing over nothing', () => {
    expect(pct(1, 3)).toBe('33%')
    expect(pct(2, 3)).toBe('67%')
    expect(pct(3, 3)).toBe('100%')
    expect(pct(0, 4)).toBe('0%')
    expect(pct(0, 0)).toBe('—')
  })
})

describe('siteStatus', () => {
  it('says a site switched elsewhere is set elsewhere, whatever its numbers', () => {
    expect(siteStatus(site({ switchLivesAt: 'Guardrails', on: true }), shadow({ models: two, compared: 5 }))).toEqual({
      status: 'idle',
      word: 'Set elsewhere',
    })
  })

  it('puts two models at one site above everything else it switches here', () => {
    expect(siteStatus(site({ on: true }), shadow({ models: two }))).toEqual({ status: 'warn', word: 'Mixed models' })
    expect(siteStatus(site(), shadow({ models: two, compared: 5 }))).toEqual({ status: 'warn', word: 'Mixed models' })
  })

  it('says a site that is on is deciding', () => {
    expect(siteStatus(site({ on: true }), undefined)).toEqual({ status: 'ok', word: 'Deciding' })
    expect(siteStatus(site({ on: true }), shadow({ models: [two[0]!], compared: 5 }))).toEqual({ status: 'ok', word: 'Deciding' })
  })

  it('says an off site with comparisons is comparing, and one without is off', () => {
    expect(siteStatus(site(), shadow({ compared: 1 }))).toEqual({ status: 'idle', word: 'Comparing' })
    expect(siteStatus(site(), shadow())).toEqual({ status: 'idle', word: 'Off' })
    expect(siteStatus(site(), undefined)).toEqual({ status: 'idle', word: 'Off' })
  })
})

describe('siteFacts', () => {
  const labels = (m: SiteShadow) => siteFacts(m).map((f) => f.label)
  const value = (m: SiteShadow, label: string) => siteFacts(m).find((f) => f.label === label)?.value

  it('says nothing for a site with no traffic', () => {
    expect(siteFacts(shadow())).toEqual([])
  })

  it('gives agreement over the answered comparisons, and counts the silent ones apart', () => {
    expect(value(shadow({ compared: 4, answered: 4, agreed: 3 }), 'Agreement')).toBe('75% of 4 answered')
    expect(value(shadow({ compared: 10, answered: 8, agreed: 6 }), 'Agreement')).toBe('75% of 8 answered, silent on 2 of 10')
    expect(value(shadow({ compared: 3, answered: 0 }), 'Agreement')).toBe('— of 0 answered, silent on 3 of 3')
  })

  it('leaves agreement out once a site has only decided alone, rather than reading 100%', () => {
    const alone = shadow({ acted: 1 })
    expect(labels(alone)).not.toContain('Agreement')
    expect(value(alone, 'Decided alone')).toBe('1 turn since it was turned on')
    expect(value(shadow({ acted: 3 }), 'Decided alone')).toBe('3 turns since it was turned on')
  })

  it('gives the speed only when it was measured', () => {
    expect(labels(shadow({ compared: 1, answered: 1 }))).not.toContain('Speed')
    expect(value(shadow({ p50Ms: 120, p99Ms: 900 }), 'Speed')).toBe('120 ms median, 900 ms at the 99th percentile')
    expect(value(shadow({ p50Ms: 120, p99Ms: null }), 'Speed')).toBe('120 ms median, 0 ms at the 99th percentile')
  })

  it('names the model only when exactly one answered', () => {
    expect(siteFacts(shadow({ models: [two[0]!] })).find((f) => f.label === 'Answered by')).toEqual({
      label: 'Answered by',
      value: 'jev-1.14',
      mono: true,
    })
    expect(labels(shadow({ models: two }))).not.toContain('Answered by')
    expect(labels(shadow())).not.toContain('Answered by')
  })

  it('gives the cost over the calls that reported usage, and says how many reported none', () => {
    expect(value(shadow({ compared: 1, answered: 1, metered: 1, tokensIn: 40 }), 'Cost')).toBe('40 input tokens over 1 call')
    expect(value(shadow({ compared: 3, acted: 2, metered: 5, tokensIn: 200 }), 'Cost')).toBe('200 input tokens over 5 calls')
    expect(value(shadow({ compared: 3, acted: 2, metered: 4, tokensIn: 160 }), 'Cost')).toBe(
      '160 input tokens over 4 calls, 1 reported none',
    )
  })

  it('says when a provider reports no usage at all, and says no cost for no traffic', () => {
    expect(value(shadow({ compared: 2 }), 'Cost')).toBe('This provider reports no token usage')
    expect(value(shadow({ acted: 2 }), 'Cost')).toBe('This provider reports no token usage')
    expect(labels(shadow())).not.toContain('Cost')
  })

  it('lists the facts in a fixed order', () => {
    const all = shadow({ compared: 2, answered: 2, agreed: 2, acted: 1, p50Ms: 80, p99Ms: 200, models: [two[0]!], metered: 3, tokensIn: 90 })
    expect(labels(all)).toEqual(['Agreement', 'Speed', 'Decided alone', 'Answered by', 'Cost'])
  })
})
