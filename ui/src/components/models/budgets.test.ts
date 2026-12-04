// The one line Data & security keeps for a release about the LLM budgets that
// moved to Models › Access & limits: what they are set to, in words.
import { describe, expect, it } from 'vitest'
import type { LlmBudgets } from '@/routes/app/admin'
import { budgetSummary, capsLabel } from './budgets'

const budgets = (over: Partial<LlmBudgets> = {}): LlmBudgets => ({ windowHours: 24, org: null, perAgent: null, agents: {}, ...over })

describe('capsLabel', () => {
  it('names the caps that are set, and reads 0 or below as none, as the gateway does', () => {
    expect(capsLabel({ tokens: 2_000_000, usd: 50 })).toBe('2,000,000 tokens and $50')
    expect(capsLabel({ tokens: null, usd: 12.5 })).toBe('$12.5')
    expect(capsLabel({ tokens: 0, usd: -1 })).toBeNull()
    expect(capsLabel(null)).toBeNull()
  })
})

describe('budgetSummary', () => {
  it('says none is set for an install that never set one', () => {
    expect(budgetSummary(budgets())).toBe('No limit is set.')
    expect(budgetSummary(undefined)).toBe('No limit is set.')
  })

  it('names each scope that has a cap, over the window', () => {
    expect(budgetSummary(budgets({ org: { tokens: 2_000_000, usd: 50 }, perAgent: { usd: 5 } }))).toBe(
      'Set now, per 24 hours: the organization, 2,000,000 tokens and $50; each agent or key, $5.',
    )
    expect(budgetSummary(budgets({ windowHours: 1, perAgent: { tokens: 100_000 } }))).toBe(
      'Set now, per 1 hour: each agent or key, 100,000 tokens.',
    )
  })
})
