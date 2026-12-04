// LLM budgets: the rolling-window ceilings the gateway checks before every
// model call (`app_settings.llm_budgets`, written by PUT /api/admin/settings
// `{llmBudgets}`). They are set on Models › Access & limits; until v0.15.1
// they were the Limits section of Data & security › Security, which names
// them in one line for a release. Pure, so vitest's node environment loads it.
import type { LlmBudgets } from '@/routes/app/admin'

type Caps = LlmBudgets['org']

/** A scope's caps in words: "2,000,000 tokens and $50", or null when it has
 *  none. A cap of 0 or below is no cap, as the gateway reads it. */
export function capsLabel(c: Caps): string | null {
  const tokens = typeof c?.tokens === 'number' && c.tokens > 0 ? `${c.tokens.toLocaleString('en-US')} tokens` : null
  const usd = typeof c?.usd === 'number' && c.usd > 0 ? `$${c.usd.toLocaleString('en-US')}` : null
  return [tokens, usd].filter(Boolean).join(' and ') || null
}

/** What the budgets are set to, in one sentence. */
export function budgetSummary(b: LlmBudgets | undefined): string {
  const org = capsLabel(b?.org ?? null)
  const each = capsLabel(b?.perAgent ?? null)
  if (!org && !each) return 'No limit is set.'
  const hours = b?.windowHours ?? 24
  const parts = [org ? `the organization, ${org}` : null, each ? `each agent or key, ${each}` : null].filter(Boolean)
  return `Set now, per ${hours} hour${hours === 1 ? '' : 's'}: ${parts.join('; ')}.`
}
