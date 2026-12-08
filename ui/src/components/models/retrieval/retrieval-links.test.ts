// The api's links into the retrieval pages, read from the Rust source (as
// guardrails.test.ts reads the guard's table) and opened against the pages'
// own tab tables: the Secrets inventory's reranker key row must land on
// Models › Retrieval models, where that key is set, and the retrieval alerts
// on Agent policy › Knowledge search, where the backfill and the rebuild are.
import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { tabFromPath } from '@/lib/route-tabs'
import { instanceAt } from '@/lib/settings-nav'
import { MODEL_TABS } from '@/routes/app/models'

const rustConst = (file: string, name: string): string => {
  const src = readFileSync(new URL(`../../../../../api/crates/${file}`, import.meta.url), 'utf8')
  const m = new RegExp(`pub const ${name}: &str = "([^"]+)";`).exec(src)
  if (!m) throw new Error(`${name} is not a string const in ${file}`)
  return m[1]!
}

describe("the api's links into the retrieval pages", () => {
  it('sends the reranker key row to Models › Retrieval models', () => {
    const href = rustConst('talaria-secret-health/src/lib.rs', 'RERANK_KEY_HREF')
    expect(href).toBe('/models/retrieval')
    // The call Models.svelte makes: the address opens that tab, not the
    // fallback.
    expect(tabFromPath(href, '/models', MODEL_TABS.map((t) => t.id), 'models')).toBe('retrieval')
    expect(MODEL_TABS.find((t) => t.id === 'retrieval')?.label).toBe('Retrieval models')
  })

  it('sends the retrieval alerts to Agent policy › Knowledge search', () => {
    const href = rustConst('talaria-alerts/src/lib.rs', 'KNOWLEDGE_SEARCH_HREF')
    const at = instanceAt(href)
    expect(at.tab).toBe('retrieval')
    expect(at.page.label).toBe('Agent policy')
    expect(at.page.tabs.find((t) => t.id === at.tab)?.label).toBe('Knowledge search')
  })
})
