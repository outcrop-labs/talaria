// What Models › Retrieval models and Knowledge search's moved notice say about
// the light GET's reply.
import { describe, expect, it } from 'vitest'
import type { RerankAdmin } from '@/components/admin/retrieval'
import { embedModelRow, RERANK_READS, rerankSummary } from './retrieval-models'

const rerank = (provider: string): RerankAdmin => ({
  providers: [
    { id: 'tei', label: 'Self-hosted (TEI)', country: 'your hardware', needsUrl: true, needsKey: false, liveCatalog: false, fallbackModels: [] },
    { id: 'cohere', label: 'Cohere', country: 'US', needsUrl: false, needsKey: true, liveCatalog: true, fallbackModels: ['rerank-v3.5'] },
  ],
  config: { provider, hasKey: false },
})

describe('embedModelRow', () => {
  it('shows the model and dimension the embedding service reported', () => {
    expect(embedModelRow({ modelId: 'BAAI/bge-small-en-v1.5', dim: 384 })).toEqual({
      kind: 'serving',
      status: 'ok',
      word: 'Serving',
      modelId: 'BAAI/bge-small-en-v1.5',
      dims: '384 dimensions',
    })
    expect(embedModelRow({ modelId: 'm', dim: 1024 })).toMatchObject({ dims: '1,024 dimensions' })
    // The probe's sentinel for a service that does not name its model is
    // shown as the probe said it.
    expect(embedModelRow({ modelId: 'unknown', dim: 1 })).toMatchObject({ modelId: 'unknown', dims: '1 dimension' })
  })

  it("quotes the probe's own error word for word", () => {
    for (const error of [
      'error sending request for url (http://127.0.0.1:8055/info)',
      'embeddings 503',
      'the embedding service returned no vector',
      '  padded: kept as sent  ',
    ]) {
      expect(embedModelRow({ error }), error).toEqual({ kind: 'failed', status: 'danger', word: 'Not answering', error })
    }
  })
})

describe('rerankSummary', () => {
  it('names the provider the reranker is set to, by its label', () => {
    expect(rerankSummary(rerank('cohere'))).toBe('It is set to Cohere.')
    expect(rerankSummary(rerank('tei'))).toBe('It is set to Self-hosted (TEI).')
    // A provider the catalog no longer lists is named by its id, not hidden.
    expect(rerankSummary(rerank('gone'))).toBe('It is set to gone.')
  })

  it('says when it is off', () => {
    expect(rerankSummary(rerank('off'))).toBe('It is off, so results stay in vector order.')
    expect(rerankSummary(rerank(''))).toBe('It is off, so results stay in vector order.')
  })
})

describe('RERANK_READS', () => {
  it("refreshes this tab's read and Knowledge search's, which names the reranker", () => {
    expect(RERANK_READS).toEqual([['rag-rerank'], ['rag-admin']])
  })
})
