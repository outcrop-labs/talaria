// The reads and writes behind Models › Decision models. One query key per
// read, so every surface that shows the decision model (the tab, a host's
// dialog, the overview's Models tile) refreshes from the same writes.
import { createQuery, type QueryClient } from '@tanstack/svelte-query'
import { delJsonOr, errorMessage, getJson, postJson, putJson } from '@/lib/fetch-json'
import { resolve, type MaybeGetter } from '@/lib/reactive-arg'
import type { CatalogReply, DecideData, DecideHost, Pick, PickView, TestResult } from './decision'

export const DECIDE_KEY = ['decide'] as const

/** The whole tab: presets, hosts, the pick, cached catalogs and Tests, the
 *  census. While a Test the server owns is running, it is read again every
 *  1.5s, so a reload mid-Test shows "Testing…" and then the result. */
export function useDecide(enabled: MaybeGetter<boolean> = true) {
  return createQuery(() => ({
    queryKey: DECIDE_KEY,
    enabled: resolve(enabled),
    queryFn: () => getJson<DecideData>('/api/admin/decide'),
    refetchInterval: (q: { state: { data?: DecideData } }) =>
      Object.values(q.state.data?.probes ?? {}).some((p) => p.state === 'running') ? 1500 : false,
  }))
}

/** The pick in words, for the overview tile: no census, no catalogs. */
export function useDecidePick(enabled: MaybeGetter<boolean> = true) {
  return createQuery(() => ({
    queryKey: [...DECIDE_KEY, 'pick'],
    enabled: resolve(enabled),
    queryFn: () => getJson<PickView>('/api/admin/decide?view=pick'),
  }))
}

export const hostModelsKey = (id: string) => ['decide-host-models', id] as const

/** One host's models, from its own catalog (cached a day by the server). */
export function useDecideHostModels(id: MaybeGetter<string>, enabled: MaybeGetter<boolean> = true) {
  return createQuery(() => {
    const host = resolve(id)
    return {
      queryKey: hostModelsKey(host),
      enabled: resolve(enabled) && !!host,
      staleTime: 60_000,
      queryFn: () => getJson<CatalogReply>(`/api/admin/decide/hosts/${encodeURIComponent(host)}/models`),
    }
  })
}

/** The endpoints on Language models that may lend a host of `preset` at
 *  `url` their key — ids and names only. */
export function useLenders(preset: MaybeGetter<string>, url: MaybeGetter<string | null>) {
  return createQuery(() => {
    const p = resolve(preset)
    const u = resolve(url)
    const q = new URLSearchParams({ preset: p })
    if (u) q.set('url', u)
    return {
      queryKey: ['decide-lenders', p, u ?? ''],
      enabled: !!p,
      staleTime: 30_000,
      queryFn: () => getJson<{ lenders: Array<{ id: string; name: string }> }>(`/api/admin/decide/lenders?${q}`),
    }
  })
}

/** Everything a decision write can change. The Language-models list is not
 *  among them: a host borrows a key, it never changes one. */
export const refreshDecide = (qc: QueryClient) =>
  Promise.all([qc.invalidateQueries({ queryKey: DECIDE_KEY }), qc.invalidateQueries({ queryKey: ['decide-host-models'] })])

export interface NewHost {
  preset: string
  label?: string
  url?: string
  wire?: string
  path?: string
  apiKey?: string
  keyFrom?: string
}

export const addHost = (body: NewHost) => postJson<{ host: DecideHost }>('/api/admin/decide/hosts', body)

export interface HostPatch {
  label?: string
  url?: string
  wire?: string
  path?: string | null
  apiKey?: string
  removeKey?: true
  keyFrom?: string | null
}

export const patchHost = (id: string, patch: HostPatch) =>
  putJson<{ host: DecideHost }>(`/api/admin/decide/hosts/${encodeURIComponent(id)}`, patch)

/** Remove a host. The host the decision model runs on answers 409
 *  `needsForce` until forced. */
export const removeHost = (id: string, force = false) =>
  delJsonOr<{ ok?: boolean; error?: string; needsForce?: boolean }>(
    `/api/admin/decide/hosts/${encodeURIComponent(id)}${force ? '?force=1' : ''}`,
    undefined,
    [409],
  ).catch((e) => ({ error: errorMessage(e) }) as { ok?: boolean; error?: string; needsForce?: boolean })

/** Set the pick (null = Off) and, with it or alone, the time budget. */
export const setPick = (body: { use?: Pick | null; timeoutMs?: number | null }) => putJson<{ use: Pick | null }>('/api/admin/decide', body)

/** Start a Test the server owns. It answers when the Test is done; a reload
 *  meanwhile reads it from the GET's `probes`. */
export const testHost = (host: string, model?: string | null, endpoint?: string | null) =>
  postJson<TestResult>(`/api/admin/decide/hosts/${encodeURIComponent(host)}/test`, {
    ...(model ? { model } : {}),
    ...(endpoint ? { endpoint } : {}),
  })

/** Switch one site over, or set the certainty it acts at. */
export const setSite = (id: string, patch: { on?: boolean; floor?: number }) => putJson('/api/admin/decide', { site: { id, ...patch } })
