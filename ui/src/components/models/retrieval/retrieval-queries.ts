// The Retrieval models tab's read. Kept apart from retrieval-models.ts, whose
// helpers vitest loads without Svelte.
import { createQuery } from '@tanstack/svelte-query'
import { getJson } from '@/lib/fetch-json'
import { RERANK_READS, type RetrievalModels } from './retrieval-models'

export const useRetrievalModels = () =>
  createQuery(() => ({
    queryKey: RERANK_READS[0],
    queryFn: (): Promise<RetrievalModels> => getJson<RetrievalModels>('/api/admin/rag/rerank'),
  }))
