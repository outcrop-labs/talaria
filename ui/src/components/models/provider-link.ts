// Links into one provider on Models › Language models. The address is the
// selection, as `?site=` is on Decision models:
//
//   /models?provider=<id>       that provider's dialog (an id survives a rename)
//   /models?endpoint=<name>     whatever prices the ledger's endpoint text: the
//                               provider of that name, or, when no provider has
//                               it any more, its usage under Removed providers
//   …&model=<id>                and that model's pricing row, in view
//
// The ledger books usage under the provider's NAME, so a link made from a
// usage row (the Cost tab's unpriced list) names the endpoint, and the page
// works out which dialog that is. Pure, so vitest's node environment loads it.

/** `/models?provider=<id>`, and the model whose pricing row to show. */
export function providerHref(id: string, model?: string): string {
  const q = new URLSearchParams({ provider: id })
  if (model) q.set('model', model)
  return `/models?${q}`
}

/** `/models?endpoint=<ledger text>` — "" is usage booked with no endpoint. */
export function endpointHref(endpoint: string, model?: string): string {
  const q = new URLSearchParams({ endpoint })
  if (model) q.set('model', model)
  return `/models?${q}`
}

export interface ProviderLink {
  provider: string | null
  /** The ledger's endpoint text; '' is a real value (no endpoint), null is
   *  "not asked". */
  endpoint: string | null
  model: string | null
}

/** The link's parts, read raw: sv-router's `searchParams.get` turns "1" into
 *  a number and "true" into a boolean, and a model id must stay as written. */
export function readProviderLink(params: URLSearchParams): ProviderLink {
  return {
    provider: params.get('provider') || null,
    endpoint: params.has('endpoint') ? (params.get('endpoint') ?? '') : null,
    model: params.get('model') || null,
  }
}

/** What a link opens: a provider's dialog, or the pricing for an endpoint
 *  text no provider carries. Nothing until the registry has answered — a
 *  name is only "removed" once the list it is missing from is known — and
 *  nothing for an id the registry does not list. */
export type LinkedProvider<E> = { kind: 'provider'; ep: E } | { kind: 'removed'; endpoint: string } | null

export function resolveProviderLink<E extends { id: string; name: string }>(
  link: ProviderLink,
  endpoints: readonly E[] | undefined,
): LinkedProvider<E> {
  if (!endpoints) return null
  if (link.provider !== null) {
    const ep = endpoints.find((e) => e.id === link.provider)
    return ep ? { kind: 'provider', ep } : null
  }
  if (link.endpoint !== null) {
    const ep = endpoints.find((e) => e.name === link.endpoint)
    return ep ? { kind: 'provider', ep } : { kind: 'removed', endpoint: link.endpoint }
  }
  return null
}

/** The query keys a link sets, cleared together when its dialog closes. */
export const PROVIDER_LINK_KEYS = ['provider', 'endpoint', 'model'] as const
