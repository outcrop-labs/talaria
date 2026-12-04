<script lang="ts">
  import { useQueryClient } from '@tanstack/svelte-query'
  import SettingsGroup from '@/components/settings/SettingsGroup.svelte'
  import SettingsHeaderRow from '@/components/settings/SettingsHeaderRow.svelte'
  import SettingsRow from '@/components/settings/SettingsRow.svelte'
  import SettingsRowAction from '@/components/settings/SettingsRowAction.svelte'
  import SettingsRowMenu from '@/components/settings/SettingsRowMenu.svelte'
  import SettingsSection from '@/components/settings/SettingsSection.svelte'
  import WaitingMark from '@/components/ui/WaitingMark.svelte'
  import Button from '@/components/ui/Button.svelte'
  import Input from '@/components/ui/Input.svelte'
  import QueryError from '@/components/ui/QueryError.svelte'
  import QueryState from '@/components/ui/QueryState.svelte'
  import SkeletonRows from '@/components/ui/SkeletonRows.svelte'
  import { useExplicitSave } from '@/components/settings/autosave.svelte'
  import { postJson } from '@/lib/fetch-json'
  import { slide } from '@/lib/motion'
  import { toastError } from '@/lib/toast.svelte'
  import { rerankSummary } from '@/components/models/retrieval/retrieval-models'
  import CollectionRow from './CollectionRow.svelte'
  import NoticeRow from './NoticeRow.svelte'
  import RowStatus from './RowStatus.svelte'
  import { COLLECTION_COLS, indexState, useCollections, useRagAdmin, type RagCollection } from './retrieval'

  // Admin governance of the RAG plane: the collections (auto + custom, with
  // who-can-search bindings and the KB spaces that feed each), service health
  // and backfill. The models it runs on — the embedding model and the
  // reranker — are on Models › Retrieval models.
  const qc = useQueryClient()
  // A new collection is named and then created with a button, so this tab's
  // header never says every change saves by itself.
  useExplicitSave()
  const collectionsQuery = useCollections()
  const ragQuery = useRagAdmin()
  const rag = $derived(ragQuery.data)
  const ragPending = $derived(ragQuery.isPending)
  const ragFailed = $derived(ragQuery.isError && rag === undefined)
  let name = $state('')
  let busy = $state(false)

  const create = async () => {
    if (!name.trim()) return
    busy = true
    try {
      await postJson('/api/rag/collections', { name: name.trim() })
      name = ''
      await qc.invalidateQueries({ queryKey: ['rag-collections'] })
    } catch (e) {
      toastError('Create failed', e)
    } finally {
      busy = false
    }
  }
  const backfill = async (action: 'backfill' | 'reindex' = 'backfill') => {
    try {
      await postJson('/api/admin/rag', { action })
    } catch (e) {
      toastError(action === 'reindex' ? 'Rebuild failed' : 'Backfill failed', e)
      return
    }
    await qc.invalidateQueries({ queryKey: ['rag-admin'] })
  }
  const rebuilding = $derived(rag?.reindex.state === 'running')
  const servicesUp = $derived(!!rag?.health.qdrant && !!rag.health.embeddings)
  // The rebuild is one heavy action over every collection, so it is offered
  // once, and only when the server says the index needs it.
  const needsRebuild = $derived(!!rag?.upgrade?.needsReindex && !rebuilding)
  const rebuildReason = $derived.by(() => {
    const indexed = rag?.upgrade?.collections ?? []
    const names = (list: typeof indexed) => list.map((c) => c.name).join(', ')
    const mismatched = indexed.filter((c) => c.dimMismatch)
    if (mismatched.length)
      return `${names(mismatched)} no longer ${mismatched.length === 1 ? 'matches' : 'match'} the embedding model, so search there is failing.`
    const missing = indexed.filter((c) => c.missing)
    if (missing.length)
      return `${names(missing)} ${missing.length === 1 ? 'is' : 'are'} not in the vector store, so search there is failing.`
    return 'A rebuild adds keyword search, so exact names and error strings rank beside meaning.'
  })
  const rebuildTone = $derived<'danger' | 'warn'>(rag?.upgrade?.collections.some((c) => indexState(c).broken) ? 'danger' : 'warn')
  const indexOf = (id: string) => rag?.upgrade?.collections.find((c) => c.id === id)
  const isBroken = (c: RagCollection) => {
    const index = indexOf(c.id)
    return !!index && indexState(index).broken
  }
  // A collection search fails in is what an admin must see first.
  const brokenFirst = (list: RagCollection[]) => [...list.filter(isBroken), ...list.filter((c) => !isBroken(c))]
  // The notice holds the one Rebuild button. A broken collection's menu
  // names it too, for someone who went to the row first.
  const rowsCarryFix = $derived(needsRebuild && (collectionsQuery.data ?? []).some(isBroken))
  const counts = (c: Record<string, number>) =>
    Object.entries(c)
      .map(([k, v]) => `${v.toLocaleString()} ${k}`)
      .join(', ')
</script>

<div class="space-y-8">
  <SettingsSection
    title="Collections"
    description="What agents and people can search, and who may search each one."
    info="Workspace activity and the knowledge base are built in. Add a collection for a domain or a team, choose who can search it, and point knowledge spaces at it to decide what it holds."
  >
    <SettingsGroup>
      {#if rebuilding}
        <SettingsRow label={rag?.reindex.phase === 'backfilling' ? 'Refilling collections from your records' : 'Rebuilding collections'} hint="Search is thin until this finishes.">
          {#snippet lead()}<WaitingMark site="admin/retrieval-reindex" size={14} />{/snippet}
        </SettingsRow>
      {:else if rag?.reindex.state === 'error'}
        <NoticeRow status="danger">The rebuild failed: {rag.reindex.error}</NoticeRow>
      {/if}
      {#if needsRebuild}
        <div transition:slide={{ duration: 150 }}>
          <NoticeRow status={rebuildTone}>
            {rebuildReason} Rebuilding recreates every collection and refills it from your records, and knowledge search runs thin
            until that finishes.
            {#snippet action()}
              <Button size="sm" variant="outline" onclick={() => void backfill('reindex')} disabled={!servicesUp}>Rebuild index</Button>
            {/snippet}
          </NoticeRow>
        </div>
      {/if}
      <QueryState query={collectionsQuery} errorTitle="Could not load the collections" errorVariant="compact">
        {#snippet skeleton()}
          <div class="px-5 py-4"><SkeletonRows rows={3} avatar /></div>
        {/snippet}
        {#snippet children(collections)}
          <SettingsHeaderRow label="Collection" menu>
            <span class={COLLECTION_COLS.entries}>Entries</span>
            <span class={COLLECTION_COLS.state}>Index</span>
          </SettingsHeaderRow>
          {#each brokenFirst(collections) as c (c.id)}
            <CollectionRow
              col={c}
              spaces={rag?.spaces ?? []}
              index={indexOf(c.id)}
              rebuild={rowsCarryFix ? { needed: isBroken(c), disabled: !servicesUp, run: () => void backfill('reindex') } : undefined}
            />
          {/each}
        {/snippet}
      </QueryState>
      <!-- Creating a collection while the list is unknown risks a duplicate of
           one that is already there — hold the button until we know what exists. -->
      <SettingsRow label="New collection" hint="Name it after what it holds." as="label" apart>
        <Input size="sm" class="w-[280px]" bind:value={name} placeholder="Sales playbook" onkeydown={(e) => e.key === 'Enter' && void create()} />
        <Button size="md" variant="outline" onclick={() => void create()} disabled={busy || !name.trim() || collectionsQuery.data === undefined}>
          Create collection
        </Button>
      </SettingsRow>
    </SettingsGroup>
  </SettingsSection>

  <SettingsSection title="Index" description="The services that build and search the index.">
    <SettingsGroup>
      <!-- A failure here must NOT paint the status rows red — "we could not
           ask" is not "the vector store is down". -->
      {#if ragPending}<div class="px-5 py-4"><SkeletonRows rows={3} /></div>{/if}
      {#if ragFailed}
        <div transition:slide={{ duration: 150 }}>
          <QueryError variant="compact" error={ragQuery.error} title="Could not load retrieval status" onRetry={() => void ragQuery.refetch()} />
        </div>
      {/if}
      {#if rag}
        <SettingsRow label="Vector store" hint="Where the index is kept.">
          {#snippet status()}<RowStatus status={rag.health.qdrant ? 'ok' : 'danger'}>{rag.health.qdrant ? 'Running' : 'Unreachable'}</RowStatus>{/snippet}
          <SettingsRowMenu label="Actions for the vector store" items={[]} />
        </SettingsRow>
        <!-- The service's health stays here, beside the index it feeds; the
             model it serves is shown with the other retrieval models. -->
        <SettingsRow label="Embeddings">
          {#snippet hint()}
            Embedding model · <a href="/models/retrieval" class="text-accent hover:underline">Models › Retrieval models</a>
          {/snippet}
          {#snippet status()}<RowStatus status={rag.health.embeddings ? 'ok' : 'danger'}>{rag.health.embeddings ? 'Running' : 'Unreachable'}</RowStatus>{/snippet}
          <SettingsRowMenu label="Actions for embeddings" items={[]} />
        </SettingsRow>
        <SettingsRow label="Backfill">
          {#snippet hint()}
            {#if rag.backfill.state === 'running'}
              Indexing the records that already exist.
            {:else if rag.backfill.state === 'error'}
              The last run failed: {rag.backfill.error}
            {:else if rag.backfill.state === 'done' && rag.backfill.counts}
              The last run indexed {counts(rag.backfill.counts)}.
            {:else}
              Indexes the records that existed before retrieval was on.
            {/if}
          {/snippet}
          {#snippet status()}
            {#if rag.backfill.state === 'running'}
              <WaitingMark site="admin/retrieval-backfill" size={14} />Running
            {:else if rag.backfill.state === 'error'}
              <RowStatus status="danger">Failed</RowStatus>
            {/if}
          {/snippet}
          <!-- A failed run is the one state the row asks a person about.
               Running it again is in the menu either way. -->
          {#if rag.backfill.state === 'error'}
            <SettingsRowAction label="Run the backfill again" onclick={() => void backfill()} disabled={rebuilding || !servicesUp}>Run backfill</SettingsRowAction>
          {/if}
          <SettingsRowMenu
            label="Actions for the backfill"
            items={[{ label: 'Run backfill', disabled: rebuilding || rag.backfill.state === 'running' || !servicesUp, onSelect: () => void backfill() }]}
          />
        </SettingsRow>
      {/if}
    </SettingsGroup>
  </SettingsSection>

  <!-- FOR ONE RELEASE ONLY: the reranker was set here through v0.15.1, and an
       operator who looks for it here is told where it went and what it is
       set to. It ships in the first release after v0.15.1; remove it in the
       release after that one. -->
  {#if rag}
    <SettingsGroup>
      <NoticeRow status="idle">
        The reranker is now on <a href="/models/retrieval" class="text-accent hover:underline">Models › Retrieval models</a>.
        {rerankSummary(rag.rerank)}
      </NoticeRow>
    </SettingsGroup>
  {/if}
</div>
