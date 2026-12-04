// Models tab client: provider presets + endpoint CRUD.
import { resolve, type MaybeGetter } from '@/lib/reactive-arg'
import { createQuery } from '@tanstack/svelte-query'
import { delJsonOr, errorMessage, getJson, getList, postJson, putJsonOr } from '@/lib/fetch-json'
import type { LlmEndpoint } from '@/lib/fleet-defs'

/** Every common US model provider, preconfigured: base URLs and provider
 *  wiring are baked in so adding one is pick → name the key env → done. NO
 *  model lists live here — a new endpoint starts empty and models are always
 *  picked from the provider's LIVE catalog, so nothing here can go stale. */
export const PROVIDER_PRESETS: Array<{
  key: string
  label: string
  provider: string
  class: 'local' | 'cloud'
  baseUrl?: string
  apiKeyEnv?: string
  /** Show the base-URL field (local/custom endpoints only). */
  configurableUrl?: boolean
}> = [
  {
    key: 'anthropic',
    label: 'Anthropic',
    provider: 'anthropic',
    class: 'cloud',
    apiKeyEnv: 'ANTHROPIC_API_KEY',
  },
  {
    key: 'openai',
    label: 'OpenAI',
    provider: 'openai',
    class: 'cloud',
    apiKeyEnv: 'OPENAI_API_KEY',
  },
  {
    key: 'google',
    label: 'Google (Gemini)',
    provider: 'custom',
    class: 'cloud',
    baseUrl: 'https://generativelanguage.googleapis.com/v1beta/openai',
    apiKeyEnv: 'GEMINI_API_KEY',
  },
  {
    key: 'x-ai',
    label: 'xAI (Grok)',
    provider: 'x-ai',
    class: 'cloud',
    apiKeyEnv: 'XAI_API_KEY',
  },
  {
    key: 'meta',
    label: 'Meta (Llama API)',
    provider: 'custom',
    class: 'cloud',
    baseUrl: 'https://api.llama.com/compat/v1',
    apiKeyEnv: 'LLAMA_API_KEY',
  },
  {
    key: 'openrouter',
    label: 'OpenRouter',
    provider: 'openrouter',
    class: 'cloud',
    apiKeyEnv: 'OPENROUTER_API_KEY',
  },
  {
    key: 'groq',
    label: 'Groq',
    provider: 'custom',
    class: 'cloud',
    baseUrl: 'https://api.groq.com/openai/v1',
    apiKeyEnv: 'GROQ_API_KEY',
  },
  {
    key: 'together',
    label: 'Together AI',
    provider: 'custom',
    class: 'cloud',
    baseUrl: 'https://api.together.xyz/v1',
    apiKeyEnv: 'TOGETHER_API_KEY',
  },
  {
    key: 'fireworks',
    label: 'Fireworks AI',
    provider: 'custom',
    class: 'cloud',
    baseUrl: 'https://api.fireworks.ai/inference/v1',
    apiKeyEnv: 'FIREWORKS_API_KEY',
  },
  {
    key: 'cerebras',
    label: 'Cerebras',
    provider: 'custom',
    class: 'cloud',
    baseUrl: 'https://api.cerebras.ai/v1',
    apiKeyEnv: 'CEREBRAS_API_KEY',
  },
  {
    key: 'perplexity',
    label: 'Perplexity',
    provider: 'custom',
    class: 'cloud',
    baseUrl: 'https://api.perplexity.ai',
    apiKeyEnv: 'PERPLEXITY_API_KEY',
  },
  {
    key: 'deepinfra',
    label: 'DeepInfra',
    provider: 'custom',
    class: 'cloud',
    baseUrl: 'https://api.deepinfra.com/v1/openai',
    apiKeyEnv: 'DEEPINFRA_API_KEY',
  },
  {
    key: 'deepseek',
    label: 'DeepSeek',
    provider: 'deepseek',
    class: 'cloud',
    apiKeyEnv: 'DEEPSEEK_API_KEY',
  },
  {
    key: 'ollama',
    label: 'Ollama (self-hosted)',
    provider: 'custom',
    class: 'local',
    baseUrl: 'http://localhost:11434/v1',
    configurableUrl: true,
  },
  {
    key: 'vllm',
    label: 'vLLM (self-hosted)',
    provider: 'custom',
    class: 'local',
    baseUrl: 'http://localhost:8000/v1',
    apiKeyEnv: 'LLM_API_KEY',
    configurableUrl: true,
  },
  { key: 'custom', label: 'Custom (OpenAI-compatible)', provider: 'custom', class: 'cloud', configurableUrl: true },
]

/** Class inference: users never pick local/cloud — LAN/loopback hosts are
 *  local, everything else (incl. keyless native providers) is cloud. */
export function inferClass(baseUrl?: string | null): 'local' | 'cloud' {
  if (!baseUrl) return 'cloud'
  const host = baseUrl.replace(/^https?:\/\//, '').split(/[/:]/)[0] ?? ''
  return /^(localhost|127\.|10\.|192\.168\.|172\.(1[6-9]|2\d|3[01])\.)/.test(host) || !host.includes('.')
    ? 'local'
    : 'cloud'
}

/** A reactive argument: pass a plain value, or a getter for values that change
 *  over a component's life (route params, selections). */

/** The provider's live catalog — what it offers right now (server-side fetch
 *  on every open; `note` explains an empty result, e.g. missing key). */
export function useAvailableModels(endpointId: MaybeGetter<string>) {
  return createQuery(() => {
    const id = resolve(endpointId)
    return {
      queryKey: ['available-models', id],
      staleTime: 60_000,
      // An empty catalog WITH a `note` (missing key, provider down) is a 200 the
      // picker explains. A non-2xx has no note and must not read as "no models".
      queryFn: (): Promise<{ models: string[]; note?: string; catalog?: Array<{ id: string; efforts: string[] | null }> }> =>
        getJson<{ models: string[]; note?: string; catalog?: Array<{ id: string; efforts: string[] | null }> }>(
          `/api/fleet/endpoints/${id}/available`,
        ),
    }
  })
}

export function useEndpoints(enabled: MaybeGetter<boolean> = true) {
  return createQuery(() => ({
    queryKey: ['fleet-endpoints'],
    enabled: resolve(enabled),
    queryFn: (): Promise<LlmEndpoint[]> => getList<LlmEndpoint>('/api/fleet/endpoints', 'endpoints'),
  }))
}

export interface AffectedAgent {
  slug: string
  asMain: boolean
  aliases: string[]
  fallbacks: number
}

/** What on the decision port leans on an endpoint a DELETE would remove: the
 *  decision model (when it runs there) and the decision hosts that borrow its
 *  key, by label — `pickHost` being the borrowing host the decision model runs
 *  on, whose decisions stop answering until it has a key of its own. */
export interface DecideAffected {
  pick: boolean
  hosts: string[]
  pickHost?: string | null
}

export interface EndpointOpResult {
  ok?: boolean
  /** The created endpoint's id (POST /api/fleet/endpoints). */
  id?: string
  error?: string
  needsForce?: boolean
  affected?: AffectedAgent[]
  /** DELETE's 409 only, when the decision port leans on the endpoint. */
  decide?: DecideAffected
  cascaded?: string[]
}

// The endpoint modals read in-band errors (`r.error`) and the 409 cascade
// answer (`{needsForce, affected}`) with no catch anywhere, so every function
// below RESOLVES an EndpointOpResult: the door's rejections fold into the
// envelope, and 409 is listed as a status-as-data answer on the PUT/DELETE.
const opErr = (e: unknown): EndpointOpResult => ({ error: errorMessage(e) })

export const addEndpoint = (e: {
  name: string
  provider: string
  baseUrl?: string | null
  class: 'local' | 'cloud'
  apiKeyEnv?: string | null
  /** Raw provider key — sealed (encrypted) server-side. */
  apiKey?: string | null
}) =>
  postJson<EndpointOpResult>('/api/fleet/endpoints', e).catch(opErr)

export const patchEndpoint = (
  id: string,
  patch: {
    class?: 'local' | 'cloud'
    priceInPerMtok?: number | null
    priceOutPerMtok?: number | null
    models?: string[]
    modelPrices?: Record<string, { in?: number; out?: number }>
    /** Admin-declared effort ladders — the whole map replaces the stored one,
     *  same read-modify-write shape as modelPrices. */
    modelEfforts?: Record<string, string[]>
    requestDefaults?: Record<string, unknown>
    /** Raw provider key — sealed server-side. A non-empty key replaces the
     *  stored one; '', null or omitted leaves it (the masked field round-trips). */
    apiKey?: string | null
    /** Clears the stored key. The only way to: an empty apiKey keeps it. */
    removeKey?: true
    force?: boolean
  },
) =>
  putJsonOr<EndpointOpResult>(`/api/fleet/endpoints/${id}`, patch, [409]).catch(opErr)

export const removeEndpoint = (id: string, force = false) =>
  delJsonOr<EndpointOpResult>(`/api/fleet/endpoints/${id}${force ? '?force=1' : ''}`, undefined, [409]).catch(opErr)
