<script lang="ts">
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import SettingsSection from '@/components/settings/SettingsSection.svelte'
  import QueryError from '@/components/ui/QueryError.svelte'
  import SkeletonRows from '@/components/ui/SkeletonRows.svelte'
  import RowStatus from '@/components/admin/RowStatus.svelte'
  import RerankSection from './RerankSection.svelte'
  import { embedModelRow } from './retrieval-models'
  import { useRetrievalModels } from './retrieval-queries'

  // Models › Retrieval models: the models knowledge search runs on. The
  // embedding model turns text into the vectors it compares, then the
  // reranker rescores what that recall found — so they read in that order.
  // The embedding model is shown, not set: the embeddings container serves
  // whatever it was started with. The collections, the index's health and
  // its repairs stay on Agent policy › Knowledge search.
  const query = useRetrievalModels()
  const data = $derived(query.data)
  const embed = $derived(data ? embedModelRow(data.embed) : null)
</script>

{#if query.isPending}
  <SettingsGroup>
    <div class="px-5 py-4"><SkeletonRows rows={3} /></div>
  </SettingsGroup>
{:else if !data}
  <!-- Nothing to fall back on: say the read failed rather than drawing a
       reranker set to Off, which the first click would then save for real. -->
  <QueryError error={query.error} title="Could not load the retrieval models" onRetry={() => void query.refetch()} />
{:else}
  <SettingsSection title="Embedding model" description="Turns text into the vectors knowledge search compares.">
    <SettingsGroup>
      <SettingsRow
        label="Model"
        info="To change it, set TALARIA_EMBED_MODEL, restart the embeddings container, then rebuild the index on Agent policy › Knowledge search."
      >
        {#snippet hint()}
          {#if embed?.kind === 'failed'}
            <!-- The probe's own words, as the api sent them. -->
            The embedding service did not answer: <span class="font-mono text-xs">{embed.error}</span>
          {:else if embed?.kind === 'serving'}
            <span class="font-mono text-xs">{embed.modelId}</span> · <span class="tabular-nums">{embed.dims}</span>
          {/if}
        {/snippet}
        {#snippet status()}
          {#if embed}<RowStatus status={embed.status}>{embed.word}</RowStatus>{/if}
        {/snippet}
      </SettingsRow>
    </SettingsGroup>
  </SettingsSection>
  <RerankSection rerank={data.rerank} />
{/if}
