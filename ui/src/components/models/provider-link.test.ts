// Links into one provider on Models › Language models, and the api's links
// and sentences that send an admin to the model settings that moved: the
// unpriced alert to Language models, where each provider prices its models,
// and a budget refusal to Access & limits. The Rust consts are read from the
// source (as retrieval-links.test.ts reads its own) and opened against the
// Models page's tab table.
import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import { tabFromPath } from '@/lib/route-tabs'
import { MODEL_TABS } from '@/routes/app/models'
import { endpointHref, providerHref, readProviderLink, resolveProviderLink } from './provider-link'

const rustConst = (file: string, name: string): string => {
  const src = readFileSync(new URL(`../../../../api/crates/${file}`, import.meta.url), 'utf8')
  const m = new RegExp(`pub const ${name}: &str = "([^"]+)";`).exec(src)
  if (!m) throw new Error(`${name} is not a string const in ${file}`)
  return m[1]!
}
const source = (file: string) => readFileSync(new URL(file, import.meta.url), 'utf8')

// What Models.svelte does with an address: the tab from its path, then the
// link from its query.
const opens = (href: string, endpoints: Array<{ id: string; name: string }> | undefined) => {
  const url = new URL(href, 'http://talaria.test')
  const tab = tabFromPath(url.pathname, '/models', MODEL_TABS.map((t) => t.id), 'models')
  return { tab, link: resolveProviderLink(readProviderLink(url.searchParams), endpoints) }
}
const ENDPOINTS = [
  { id: '3f2a9c1e-0000-4000-8000-000000000001', name: 'openrouter' },
  { id: '3f2a9c1e-0000-4000-8000-000000000002', name: 'Z.ai coding plan' },
]

describe('a link into one provider', () => {
  it("opens a provider's dialog by its id, at a model's pricing row", () => {
    const href = providerHref(ENDPOINTS[0]!.id, 'z-ai/glm-4.6')
    expect(href).toBe('/models?provider=3f2a9c1e-0000-4000-8000-000000000001&model=z-ai%2Fglm-4.6')
    expect(opens(href, ENDPOINTS)).toEqual({ tab: 'models', link: { kind: 'provider', ep: ENDPOINTS[0] } })
    expect(readProviderLink(new URL(href, 'http://t').searchParams).model).toBe('z-ai/glm-4.6')
  })

  it('opens the provider a usage row was booked under, by the name the ledger keeps', () => {
    const href = endpointHref('Z.ai coding plan', 'glm-4.6')
    expect(href).toBe('/models?endpoint=Z.ai+coding+plan&model=glm-4.6')
    expect(opens(href, ENDPOINTS).link).toEqual({ kind: 'provider', ep: ENDPOINTS[1] })
  })

  it('opens Removed providers for a name no provider has any more, and for usage booked with none', () => {
    expect(opens(endpointHref('old-groq', 'llama'), ENDPOINTS).link).toEqual({ kind: 'removed', endpoint: 'old-groq' })
    const none = endpointHref('', 'gpt-4o')
    expect(none).toBe('/models?endpoint=&model=gpt-4o')
    expect(opens(none, ENDPOINTS).link).toEqual({ kind: 'removed', endpoint: '' })
  })

  it('opens nothing until the registry answers, and nothing for an id it does not list', () => {
    expect(opens(endpointHref('old-groq'), undefined).link).toBeNull()
    expect(opens(providerHref('nope'), ENDPOINTS).link).toBeNull()
    expect(opens('/models', ENDPOINTS).link).toBeNull()
  })

  it('keeps a model id exactly as written, where sv-router would have read a number', () => {
    const link = readProviderLink(new URL(providerHref('7', '1e3'), 'http://t').searchParams)
    expect(link).toEqual({ provider: '7', endpoint: null, model: '1e3' })
  })
})

describe("the api's links to the model settings that moved", () => {
  it('sends the unpriced alert to Models › Language models, where each provider prices its models', () => {
    const href = rustConst('talaria-alerts/src/lib.rs', 'UNPRICED_HREF')
    expect(href).toBe('/models')
    expect(opens(href, ENDPOINTS).tab).toBe('models')
    expect(MODEL_TABS.find((t) => t.id === 'models')?.label).toBe('Language models')
  })

  it("names the tab a budget refusal's fix is on, by the label the tab shows", () => {
    const at = rustConst('talaria-gateway/src/budget.rs', 'BUDGETS_AT')
    expect(at).toBe(`Models → ${MODEL_TABS.find((t) => t.id === 'access')?.label}`)
    expect(at).toBe('Models → Access & limits')
  })
})

describe('where pricing and budgets are edited', () => {
  it("prices models in the provider's dialog, and leaves the Cost tab a list that links there", () => {
    expect(source('../../routes/app/ModelsEndpointModal.svelte')).toContain('<ModelPricing')
    const cost = source('../observability/UnpricedPanel.svelte')
    expect(cost).toContain('endpointHref(m.endpoint, m.model)')
    for (const write of ['setPrice', 'clearPrice', 'retryLookup', '<Modal']) expect(cost, write).not.toContain(write)
  })

  it("prices a self-hosted provider's cloud history in its dialog, where a link from Cost or its row's count lands", () => {
    // The link opens the provider of that name whatever its class
    // (resolveProviderLink above), so the dialog must carry Pricing for a
    // self-hosted one with cloud usage under its name: showsPricing decides.
    const modal = source('../../routes/app/ModelsEndpointModal.svelte')
    expect(modal).toContain('showsPricing(ep, ')
    expect(modal).toContain('{#if pricing}')
    // Its own models are $0, and the lookup asks cloud providers only.
    expect(modal).toContain("models={ep.class === 'cloud' ? ep.models : []}")
    expect(modal).toContain("live={ep.class === 'cloud'}")
  })

  it("keeps a provider's dialog open when Hosting moves its row to the other group", () => {
    // A row is torn down when its class moves it between Self-hosted and
    // Cloud, so a dialog the row owned closed mid-edit. The page owns it.
    expect(source('../../routes/app/ModelsEndpointCard.svelte')).not.toContain('ModelsEndpointModal')
    const page = source('../../routes/app/Models.svelte')
    expect(page).toContain('onManage={(focus) => manage(e.id, focus)}')
    expect(page).toContain('<ModelsEndpointModal ep={managing} focusKey={manageKey}')
  })

  it('sets the LLM budgets on Access & limits, and no longer on Data & security', () => {
    expect(source('../../routes/app/ModelsBudgetsPanel.svelte')).toContain('llmBudgets: {')
    expect(source('../../routes/app/Models.svelte')).toContain('<ModelsBudgetsPanel />')
    const security = source('../../routes/app/AdminSettingsPanel.svelte')
    expect(security).not.toContain('llmBudgets: {')
    expect(security).toContain('href="/models/access"')
  })
})
