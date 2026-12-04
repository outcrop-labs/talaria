// Models › Retrieval models: the reranker and the embedding model, as the
// light GET /api/admin/rag/rerank sends them, and what their rows say. That
// read probes only the embedding service, never the vector store, so the tab
// loads while Qdrant is down. Knowledge search keeps the heavy /api/admin/rag
// (health, the index, the repair runs), and still names the reranker from it.
//
// Runtime-dependency-free, like components/models/fitness.ts, so vitest's
// node environment can load it; the query is in retrieval-queries.ts.
import type { DotStatus } from '@/components/ui/chip'
import type { RerankAdmin } from '@/components/admin/retrieval'

/** What the embedding service said it serves, or its own words for why it
 *  could not say. */
export type EmbedProbe = { modelId: string; dim: number } | { error: string }

export interface RetrievalModels {
  rerank: RerankAdmin
  embed: EmbedProbe
}

/** Both reads a reranker write changes: this tab's, and Knowledge search's,
 *  which names the reranker in its moved notice. */
export const RERANK_READS = [['rag-rerank'], ['rag-admin']] as const

/** The Embedding model row, read-only: what the probe reported, or the
 *  probe's error exactly as the api sent it — never reworded, never trimmed. */
export type EmbedModelRow =
  | { kind: 'serving'; status: DotStatus; word: string; modelId: string; dims: string }
  | { kind: 'failed'; status: DotStatus; word: string; error: string }

export function embedModelRow(embed: EmbedProbe): EmbedModelRow {
  if ('error' in embed) return { kind: 'failed', status: 'danger', word: 'Not answering', error: embed.error }
  return {
    kind: 'serving',
    status: 'ok',
    word: 'Serving',
    modelId: embed.modelId,
    dims: `${embed.dim.toLocaleString('en-US')} ${embed.dim === 1 ? 'dimension' : 'dimensions'}`,
  }
}

/** The one-line summary Knowledge search shows where the reranker was. */
export function rerankSummary(rerank: RerankAdmin): string {
  const { provider } = rerank.config
  if (!provider || provider === 'off') return 'It is off, so results stay in vector order.'
  const label = rerank.providers.find((p) => p.id === provider)?.label ?? provider
  return `It is set to ${label}.`
}
